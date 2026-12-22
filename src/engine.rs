//! The entry point: compiles Pine Script source and runs it.

use barscope_core::{
    CompileOptions, CompiledScript, DataContext, Diagnostic, InputDecl, InputValues, Language,
    LineIndex, ScriptEngine, SeriesRequest, Severity, StudyOutput,
};

use crate::check::check;
use crate::eval::{EvalError, run};
use crate::parser::parse;
use crate::program::Program;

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
            program,
            source: source.to_string(),
            lines: LineIndex::new(source),
        }))
    }
}

/// A compiled script. It keeps the source, because the errors of a run have a line and a column.
struct CompiledPine {
    program: Program,
    inputs: Vec<InputDecl>,
    source: String,
    lines: LineIndex,
}

impl CompiledScript for CompiledPine {
    fn inputs(&self) -> &[InputDecl] {
        &self.inputs
    }

    fn data_requests(&self, _inputs: &InputValues) -> Vec<SeriesRequest> {
        Vec::new()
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
