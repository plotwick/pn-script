//! The entry point: compiles Pine Script source and runs it.

use std::sync::Arc;
use study_core::{
    CompileOptions, CompiledScript, DataContext, Diagnostic, InputDecl, InputValues, Language,
    LineIndex, ScriptEngine, SeriesRequest, Severity, StudyOutput,
};

use crate::check::check;
use crate::eval::{EvalError, run};
use crate::parser::parse;
use crate::program::Program;
use crate::security::resolve;

/// The Pine Script language.
#[derive(Debug, Clone, Copy, Default)]
pub struct PineEngine;

impl ScriptEngine for PineEngine {
    fn language(&self) -> Language {
        Language::Pine
    }

    fn compile(
        &self,
        source: &str,
        opts: &CompileOptions,
    ) -> Result<Box<dyn CompiledScript>, Vec<Diagnostic>> {
        let (script, diagnostics) = parse(source);
        if diagnostics.iter().any(|d| d.severity == Severity::Error) {
            return Err(diagnostics);
        }
        let program = check(&script, source, opts.name)?;
        Ok(Box::new(CompiledPine {
            inputs: program.inputs.iter().map(|i| i.decl.clone()).collect(),
            program: Arc::new(program),
            source: source.into(),
            lines: Arc::new(LineIndex::new(source)),
        }))
    }
}

/// A compiled script. It keeps the source, because the errors of a run have a line and a column.
#[derive(Clone)]
struct CompiledPine {
    program: Arc<Program>,
    inputs: Vec<InputDecl>,
    source: Arc<str>,
    lines: Arc<LineIndex>,
}

struct Stream {
    script: CompiledPine,
    cache: crate::eval::Cache,
}

impl study_core::LiveScript for Stream {
    fn update(
        &mut self,
        data: &dyn DataContext,
        inputs: &InputValues,
    ) -> Result<StudyOutput, Vec<Diagnostic>> {
        if data.live_bar().is_none() || data.primary().bars.is_empty() {
            self.cache = Default::default();
            return self.script.run(data, inputs);
        }
        crate::eval::evaluate(&self.script.program, data, inputs, Some(&mut self.cache)).map_err(
            |e| {
                vec![Diagnostic::error(
                    e.code,
                    e.message,
                    e.span,
                    &self.script.source,
                    &self.script.lines,
                )]
            },
        )
    }
}

impl CompiledScript for CompiledPine {
    fn start_live(&self) -> Option<Box<dyn study_core::LiveScript>> {
        Some(Box::new(Stream {
            script: self.clone(),
            cache: Default::default(),
        }))
    }

    fn warnings(&self) -> &[Diagnostic] {
        &self.program.warnings
    }

    fn inputs(&self) -> &[InputDecl] {
        &self.inputs
    }

    /// A request with an error is not in the list, because `run` reports the error.
    fn data_requests(&self, inputs: &InputValues) -> Vec<SeriesRequest> {
        let mut requests = Vec::new();
        for site in &self.program.requests {
            let Ok(request) = resolve(site, &self.program, inputs) else {
                continue;
            };
            let is_chart = request.symbol.is_none() && request.timeframe.is_none();
            if !is_chart && !requests.contains(&request) {
                requests.push(request);
            }
        }
        requests
    }

    fn run(
        &self,
        ctx: &dyn DataContext,
        inputs: &InputValues,
    ) -> Result<StudyOutput, Vec<Diagnostic>> {
        run(&self.program, ctx, inputs).map_err(|error| {
            let EvalError {
                code,
                message,
                span,
            } = error;
            let error = Diagnostic::error(code, message, span, &self.source, &self.lines);
            vec![error]
        })
    }
}
