//! The lines, labels, and boxes of one run.

use std::collections::VecDeque;
use std::rc::Rc;

use study_core::{Color, CurveStyle, Extend, FontSize, LabelStyle, YLoc};

use crate::builtins::array::ElemType;
use crate::value::Value;

/// The default count of objects of one kind (reference manual, entry `indicator`).
const DEFAULT_COUNT: usize = 50;

/// The largest count of objects of one kind that a script can select.
const MAX_COUNT: i64 = 500;

/// The limits from the `indicator` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    pub lines: usize,
    pub labels: usize,
    pub boxes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            lines: DEFAULT_COUNT,
            labels: DEFAULT_COUNT,
            boxes: DEFAULT_COUNT,
        }
    }
}

impl Limits {
    /// Reads an argument such as `max_lines_count`. The possible values are 1 to 500.
    pub fn count(value: Option<i64>) -> usize {
        value.map_or(DEFAULT_COUNT, |count| count.clamp(1, MAX_COUNT) as usize)
    }
}

/// An x value of `None` and a y value of NaN are `na`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LineObj {
    pub x1: Option<i64>,
    pub y1: f64,
    pub x2: Option<i64>,
    pub y2: f64,
    /// True if the x values are times, and not bar indexes.
    pub is_time: bool,
    pub extend: Extend,
    pub color: Color,
    pub curve: CurveStyle,
    pub width: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LabelObj {
    pub x: Option<i64>,
    pub y: f64,
    pub is_time: bool,
    pub yloc: YLoc,
    pub text: Rc<str>,
    pub color: Color,
    pub text_color: Color,
    pub style: LabelStyle,
    pub size: FontSize,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BoxObj {
    pub left: Option<i64>,
    pub top: f64,
    pub right: Option<i64>,
    pub bottom: f64,
    pub is_time: bool,
    pub extend: Extend,
    pub border_color: Color,
    pub border_width: u8,
    pub border_curve: CurveStyle,
    pub bg_color: Color,
    pub text: Rc<str>,
    pub text_color: Color,
}

/// The live objects of one kind, oldest first.
#[derive(Debug, Clone)]
pub(crate) struct Records<T> {
    /// The ids go up, so a search is fast.
    live: VecDeque<(u32, T)>,
    /// An id is never used again, so the id of a deleted object finds nothing.
    next: u32,
    max: usize,
}

impl<T: Clone> Records<T> {
    fn new(max: usize) -> Self {
        Self {
            live: VecDeque::new(),
            next: 0,
            max,
        }
    }

    /// Adds an object and gives its id. If there are too many, the oldest live object goes away.
    pub fn add(&mut self, object: T) -> u32 {
        let id = self.next;
        self.next += 1;
        self.live.push_back((id, object));
        if self.live.len() > self.max {
            self.live.pop_front();
        }
        id
    }

    fn index(&self, id: u32) -> Option<usize> {
        self.live.binary_search_by_key(&id, |(id, _)| *id).ok()
    }

    /// `None` means that the object does not exist now.
    pub fn get_mut(&mut self, id: u32) -> Option<&mut T> {
        let index = self.index(id)?;
        Some(&mut self.live[index].1)
    }

    pub fn delete(&mut self, id: u32) {
        if let Some(index) = self.index(id) {
            self.live.remove(index);
        }
    }

    /// Makes a new object with the same properties.
    pub fn copy(&mut self, id: u32) -> Option<u32> {
        let object = self.get_mut(id)?.clone();
        Some(self.add(object))
    }

    pub fn live(&self) -> impl Iterator<Item = (u32, &T)> {
        self.live.iter().map(|(id, object)| (*id, object))
    }
}

/// All objects of one run.
#[derive(Debug, Clone)]
pub(crate) struct ObjectStore {
    pub lines: Records<LineObj>,
    pub labels: Records<LabelObj>,
    pub boxes: Records<BoxObj>,
    pub tables: Records<study_core::Table>,
}

impl ObjectStore {
    pub fn new(limits: Limits) -> Self {
        Self {
            lines: Records::new(limits.lines),
            labels: Records::new(limits.labels),
            boxes: Records::new(limits.boxes),
            tables: Records::new(9),
        }
    }

    /// The items of `line.all`, `label.all`, or `box.all`. The oldest object is first.
    pub fn all(&self, kind: ElemType) -> Vec<Value> {
        match kind {
            ElemType::Line => self.lines.live().map(|(id, _)| Value::Line(id)).collect(),
            ElemType::Label => self.labels.live().map(|(id, _)| Value::Label(id)).collect(),
            ElemType::Box => self.boxes.live().map(|(id, _)| Value::Box(id)).collect(),
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(records: &Records<&'static str>) -> Vec<(u32, &'static str)> {
        records.live().map(|(id, object)| (id, *object)).collect()
    }

    #[test]
    fn a_new_object_over_the_limit_removes_the_oldest_one() {
        let mut records = Records::new(2);
        assert_eq!(["a", "b", "c"].map(|name| records.add(name)), [0, 1, 2]);
        assert_eq!(live(&records), [(1, "b"), (2, "c")]);
        assert_eq!(records.get_mut(0), None);
    }

    #[test]
    fn a_deleted_object_is_not_in_the_count() {
        let mut records = Records::new(3);
        for name in ["a", "b", "c"] {
            records.add(name);
        }
        records.delete(1);
        // There is a place for this object, so the oldest one stays.
        records.add("d");
        assert_eq!(live(&records), [(0, "a"), (2, "c"), (3, "d")]);
        records.add("e");
        assert_eq!(live(&records), [(2, "c"), (3, "d"), (4, "e")]);
    }

    #[test]
    fn an_id_is_never_used_again() {
        let mut records = Records::new(3);
        let first = records.add("a");
        records.delete(first);
        records.delete(first);
        assert_eq!(records.add("b"), 1);
        assert_eq!(records.get_mut(first), None);
        assert_eq!(records.copy(first), None);
    }

    #[test]
    fn a_copy_is_a_new_object() {
        let mut records = Records::new(3);
        let first = records.add("a");
        let copy = records.copy(first).unwrap();
        *records.get_mut(copy).unwrap() = "b";
        assert_eq!(live(&records), [(0, "a"), (1, "b")]);
    }

    #[test]
    fn a_limit_is_from_1_to_500() {
        let counts = [None, Some(3), Some(500), Some(501), Some(0)].map(Limits::count);
        assert_eq!(counts, [50, 3, 500, 500, 1]);
    }
}
