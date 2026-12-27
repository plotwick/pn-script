//! Incremental evaluation. Keep the state at the end of the last closed bar.
//! Each update starts there. Only varip values survive between ticks of an open bar.

use super::{
    Child, Column, EvalError, Fault, Frame, Heap, Instance, ObjectStore, Slot, Value, kept_weight,
};
use crate::builtins::array::ArrayRef;
use std::collections::HashMap;
use std::rc::Rc;
use study_core::{Bar, DiagnosticCode, InputValues, LiveBar, Span, TimeFrame};

#[derive(Default)]
pub(crate) struct Cache {
    committed: Option<Snapshot>,
    previous: Option<Snapshot>,
    // An update to another series can cause the host to run the same tick again.
    before_tick: Intrabar,
}

struct Snapshot {
    symbol: String,
    timeframe: TimeFrame,
    tick_size: f64,
    zone: chrono_tz::Tz,
    inputs: InputValues,
    bars: Vec<Bar>,
    update: Option<LiveBar>,
    globals: Vec<Slot>,
    root: Frame,
    columns: Vec<Column>,
    objects: ObjectStore,
    frames: usize,
}

impl Snapshot {
    fn save(vm: &Instance, inputs: &InputValues, count: usize, update: Option<LiveBar>) -> Self {
        let series = vm.market.series;
        Self {
            symbol: series.symbol.clone(),
            timeframe: series.timeframe,
            tick_size: vm.market.tick_size,
            zone: vm.market.zone,
            inputs: inputs.clone(),
            bars: series.bars[..count].to_vec(),
            update,
            globals: vm.globals.clone(),
            root: vm.root.clone(),
            columns: vm.columns.clone(),
            objects: vm.objects.clone(),
            frames: vm.frames,
        }
    }

    fn matches(&self, vm: &Instance, inputs: &InputValues, count: usize) -> bool {
        let series = vm.market.series;
        self.symbol == series.symbol
            && self.timeframe == series.timeframe
            && self.zone == vm.market.zone
            && self.tick_size == vm.market.tick_size
            && self.inputs == *inputs
            && self.bars == series.bars[..count]
    }

    fn restore(&self, vm: &mut Instance) -> Result<(), Fault> {
        let mut fork = Fork {
            heap: &vm.market.heap,
            arrays: HashMap::new(),
        };
        vm.frames = self.frames;
        vm.objects = self.objects.clone();
        vm.globals = self.globals.clone();
        vm.root = self.root.clone();
        fork.slots(&mut vm.globals)?;
        fork.frame(&mut vm.root)?;
        let size = vm.market.series.bars.len();
        vm.columns = self.columns.clone();
        for col in &mut vm.columns {
            col.values.resize(size, f64::NAN);
            if let Some(colors) = &mut col.colors {
                colors.resize(size, None);
            }
            for value in col.settings.iter_mut().flatten() {
                fork.value(value)?;
            }
        }
        Ok(())
    }
}

// Values use reference counting. Cloning an array handle alone would let an open
// bar mutate the saved state. Copy each array once, including aliases in history.
struct Fork<'a> {
    heap: &'a Heap,
    arrays: HashMap<usize, ArrayRef>,
}

impl Fork<'_> {
    fn value(&mut self, value: &mut Value) -> Result<(), Fault> {
        match value {
            Value::Array(array) => {
                let id = Rc::as_ptr(array) as usize;
                let copy = match self.arrays.entry(id) {
                    std::collections::hash_map::Entry::Occupied(e) => e.get().clone(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(array.borrow().copy_to(self.heap)?).clone()
                    }
                };
                *array = copy;
            }
            Value::Tuple(items) => {
                for v in Rc::make_mut(items) {
                    self.value(v)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn slots(&mut self, slots: &mut [Slot]) -> Result<(), Fault> {
        for slot in slots {
            if let Some(value) = &mut slot.current {
                self.value(value)?;
            }
            if let Some(history) = &mut slot.history {
                let mut before = None;
                for (_, value) in history {
                    self.heap.grow(kept_weight(before, value), "strings")?;
                    self.value(value)?;
                    before = Some(&*value);
                }
            }
        }
        Ok(())
    }

    fn frame(&mut self, frame: &mut Frame) -> Result<(), Fault> {
        self.slots(&mut frame.slots)?;
        for child in &mut frame.children {
            match child {
                Child::User(f) => self.frame(f)?,
                Child::Builtin(state) => {
                    for v in state.kept_values() {
                        self.value(v)?;
                    }
                }
                Child::Empty => {}
            }
        }
        Ok(())
    }
}

// Keep only varip values and the calls that own them. A function may have
// run for the first time on this candle, so the checkpoint may lack its frame.
#[derive(Default)]
struct Intrabar {
    values: Vec<(usize, Value)>,
    calls: Vec<SavedCall>,
}

struct SavedCall {
    index: usize,
    slots: Vec<super::SlotInfo>,
    sites: u32,
    state: Intrabar,
}

impl Intrabar {
    fn capture(slots: &[Slot], children: &[Child]) -> Self {
        let mut saved = Self::default();
        for (i, slot) in slots.iter().enumerate() {
            if slot.intrabar
                && let Some(value) = &slot.current
            {
                saved.values.push((i, value.clone()));
            }
        }
        for (index, child) in children.iter().enumerate() {
            let Child::User(f) = child else { continue };
            let state = Self::capture(&f.slots, &f.children);
            if !state.values.is_empty() || !state.calls.is_empty() {
                saved.calls.push(SavedCall {
                    index,
                    slots: f
                        .slots
                        .iter()
                        .map(|slot| super::SlotInfo {
                            intrabar: slot.intrabar,
                            has_history: slot.history.is_some(),
                        })
                        .collect(),
                    sites: f.children.len() as u32,
                    state,
                });
            }
        }
        saved
    }

    fn apply(
        &self,
        slots: &mut [Slot],
        children: &mut [Child],
        bar: usize,
        frames: &mut usize,
        fork: &mut Fork,
    ) -> Result<(), Fault> {
        for (index, value) in &self.values {
            let mut value = value.clone();
            fork.value(&mut value)?;
            // This is also the value at the close if the tick never assigns it again.
            slots[*index].set(bar, value, fork.heap)?;
        }
        for call in &self.calls {
            let child = &mut children[call.index];
            if matches!(child, Child::Empty) {
                *frames += 1;
                if *frames > super::MAX_FRAMES {
                    return Err("the functions of this script have too many calls"
                        .to_string()
                        .into());
                }
                *child = Child::User(Box::new(Frame::new(&call.slots, call.sites)));
            }
            if let Child::User(f) = child {
                call.state
                    .apply(&mut f.slots, &mut f.children, bar, frames, fork)?;
            }
        }
        Ok(())
    }
}

impl Cache {
    pub(super) fn update(
        &mut self,
        vm: &mut Instance,
        tick: LiveBar,
        inputs: &InputValues,
    ) -> Result<(), EvalError> {
        let bars = &vm.market.series.bars;
        let i = bars.len() - 1;
        let can_reuse = vm.program.requests.is_empty();
        let fault = |e: Fault| EvalError {
            code: DiagnosticCode::Runtime,
            message: e.message,
            span: Span::new(0, 0),
        };
        if can_reuse
            && let Some(old) = &self.previous
            && old.update == Some(tick)
            && old.matches(vm, inputs, i + 1)
        {
            return old.restore(vm).map_err(fault);
        }
        if can_reuse
            && self
                .previous
                .as_ref()
                .is_some_and(|p| p.matches(vm, inputs, i) && p.update.is_some_and(|u| u.confirmed))
        {
            self.committed = self.previous.take();
        }
        let previous = self.previous.as_ref().filter(|p| {
            p.bars.len() == i + 1
                && p.bars[i].time == bars[i].time
                && p.inputs == *inputs
                && p.symbol == vm.market.series.symbol
                && p.timeframe == vm.market.series.timeframe
                && p.zone == vm.market.zone
                && p.tick_size == vm.market.tick_size
        });
        let replay = previous.is_some_and(|p| p.update == Some(tick));
        let next_seed = if replay {
            None
        } else if let Some(old) = previous
            && !tick.first
            && old.update.is_some_and(|u| !u.confirmed)
        {
            Some(Intrabar::capture(&old.globals, &old.root.children))
        } else {
            Some(Intrabar::default())
        };
        if can_reuse
            && let Some(base) = &self.committed
            && base.matches(vm, inputs, i)
        {
            base.restore(vm).map_err(fault)?;
        } else {
            vm.run_bars(0..i)?;
            if can_reuse {
                let mut base = Snapshot::save(vm, inputs, i, None);
                // The historical part of this run and the checkpoint need separate arrays.
                let heap = Heap::default();
                let mut copy = Fork {
                    heap: &heap,
                    arrays: HashMap::new(),
                };
                copy.slots(&mut base.globals).map_err(fault)?;
                copy.frame(&mut base.root).map_err(fault)?;
                for column in &mut base.columns {
                    for value in column.settings.iter_mut().flatten() {
                        copy.value(value).map_err(fault)?;
                    }
                }
                self.committed = Some(base);
            }
        }
        let seed = next_seed.as_ref().unwrap_or(&self.before_tick);
        let mut fork = Fork {
            heap: &vm.market.heap,
            arrays: HashMap::new(),
        };
        seed.apply(
            &mut vm.globals,
            &mut vm.root.children,
            i,
            &mut vm.frames,
            &mut fork,
        )
        .map_err(fault)?;
        vm.run_bars(i..i + 1)?;
        if let Some(seed) = next_seed {
            self.before_tick = seed;
        }
        self.previous = Some(Snapshot::save(vm, inputs, i + 1, Some(tick)));
        Ok(())
    }
}
