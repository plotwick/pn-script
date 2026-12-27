//! `array.*`, and the array value.
//!
//! The rules come from the user manual, page "Arrays", and from the entries `array.*` of the
//! reference manual. One rule is different: a slice is a copy. It does not see a later change of
//! its source, and a script cannot write to it.

use std::cell::{Cell, RefCell, RefMut};
use std::cmp::Ordering;
use std::rc::Rc;

use super::{Args, Builtin, Cx, Fault, Kind, Param, Ret, text};
use crate::ast::BinOp;
use crate::value::{Ty, Value, compare};

type Result<T = Value> = std::result::Result<T, Fault>;

/// The limit for the size of an array (user manual, page "Arrays").
const MAX_ITEMS: usize = 100_000;

/// The limit for all arrays of a run together, and for the old strings of its variables. An item
/// counts as 1, and a string counts more. The history of a variable can keep one array or one
/// string for each bar, so the limit for one of them is not sufficient.
const MAX_HEAP: usize = 5_000_000;

/// The type of the items of an array.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ElemType {
    Int,
    Float,
    Bool,
    Str,
    Color,
    Line,
    Label,
    Box,
}

impl ElemType {
    pub fn ty(self) -> Ty {
        match self {
            Self::Int => Ty::Int,
            Self::Float => Ty::Float,
            Self::Bool => Ty::Bool,
            Self::Str => Ty::Str,
            Self::Color => Ty::Color,
            Self::Line => Ty::Line,
            Self::Label => Ty::Label,
            Self::Box => Ty::Box,
        }
    }

    /// `None` means that an array cannot have such items.
    pub fn of(ty: &Ty) -> Option<Self> {
        Some(match ty {
            Ty::Int => Self::Int,
            Ty::Float => Self::Float,
            Ty::Bool => Self::Bool,
            Ty::Str => Self::Str,
            Ty::Color => Self::Color,
            Ty::Line => Self::Line,
            Ty::Label => Self::Label,
            Ty::Box => Self::Box,
            _ => return None,
        })
    }

    /// Tells if the check pass permits an item of this type.
    pub fn accepts(self, ty: &Ty) -> bool {
        self.ty() == *ty || (self == Self::Float && *ty == Ty::Int)
    }

    /// The name of the type of the array.
    pub fn array_name(self) -> &'static str {
        match self {
            Self::Int => "array<int>",
            Self::Float => "array<float>",
            Self::Bool => "array<bool>",
            Self::Str => "array<string>",
            Self::Color => "array<color>",
            Self::Line => "array<line>",
            Self::Label => "array<label>",
            Self::Box => "array<box>",
        }
    }

    /// Changes a value into an item. An integer becomes a float in an array of floats.
    fn item(self, value: Value, version: u32) -> Result {
        Ok(match (self, value) {
            // Version 6 has no bool that is `na`.
            (Self::Bool, Value::Na) if version >= 6 => Value::Bool(false),
            (_, Value::Na) => Value::Na,
            (Self::Float, Value::Int(value)) => Value::Float(value as f64),
            (_, value) if value.ty() == self.ty() => value,
            (_, value) => {
                let found = value.ty().with_article();
                return Err(format!("an {} cannot get {found}", self.array_name()).into());
            }
        })
    }
}

/// The count of the items in all arrays of a run, with the old strings of its variables.
#[derive(Debug, Clone, Default)]
pub(crate) struct Heap(Rc<Cell<usize>>);

impl Heap {
    /// Adds the weight of values that stay in memory. `what` is the kind of the values.
    pub fn grow(&self, weight: usize, what: &str) -> Result<()> {
        let total = self.0.get() + weight;
        if total > MAX_HEAP {
            return Err(format!("the {what} of this script use too much memory").into());
        }
        self.0.set(total);
        Ok(())
    }

    pub fn shrink(&self, weight: usize) {
        self.0.set(self.0.get() - weight);
    }
}

/// What a script can do with an array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    Write,
    /// The result of `array.slice`.
    Slice,
    /// `line.all`, `label.all`, or `box.all`.
    ReadOnly,
}

#[derive(Debug)]
pub(crate) struct ArrayData {
    elem: ElemType,
    items: Vec<Value>,
    access: Access,
    heap: Heap,
    /// The part of `heap` that belongs to this array.
    weight: usize,
}

pub(crate) type ArrayRef = Rc<RefCell<ArrayData>>;

fn weight(value: &Value) -> usize {
    1 + text_weight(value)
}

/// The weight of the text of a string. All other values have no text.
pub(crate) fn text_weight(value: &Value) -> usize {
    match value {
        Value::Str(text) => text.len() / size_of::<Value>(),
        Value::Tuple(items) => items.iter().map(text_weight).sum(),
        _ => 0,
    }
}

impl ArrayData {
    /// Preserve aliases within a single tick while isolating mutable arrays from rollback.
    pub fn copy_to(&self, heap: &Heap) -> Result<ArrayRef> {
        heap.grow(self.weight, "arrays")?;
        Ok(Rc::new(RefCell::new(Self {
            elem: self.elem,
            items: self.items.clone(),
            access: self.access,
            heap: heap.clone(),
            weight: self.weight,
        })))
    }

    pub fn new(heap: &Heap, elem: ElemType, access: Access, items: Vec<Value>) -> Result<ArrayRef> {
        let mut data = Self {
            elem,
            items: Vec::new(),
            access,
            heap: heap.clone(),
            weight: 0,
        };
        data.append(items)?;
        Ok(Rc::new(RefCell::new(data)))
    }

    pub fn elem(&self) -> ElemType {
        self.elem
    }

    pub fn items(&self) -> &[Value] {
        &self.items
    }

    fn grow(&mut self, items: usize, weight: usize) -> Result<()> {
        if self.items.len() + items > MAX_ITEMS {
            return Err(size_limit());
        }
        self.heap.grow(weight, "arrays")?;
        self.weight += weight;
        Ok(())
    }

    fn shrink(&mut self, weight: usize) {
        self.heap.shrink(weight);
        self.weight -= weight;
    }

    fn append(&mut self, mut items: Vec<Value>) -> Result<()> {
        self.grow(items.len(), items.iter().map(weight).sum())?;
        self.items.append(&mut items);
        Ok(())
    }

    fn insert(&mut self, index: usize, value: Value) -> Result<()> {
        self.grow(1, weight(&value))?;
        self.items.insert(index, value);
        Ok(())
    }

    fn replace(&mut self, index: usize, value: Value) -> Result<()> {
        self.grow(0, weight(&value))?;
        let old = std::mem::replace(&mut self.items[index], value);
        self.shrink(weight(&old));
        Ok(())
    }

    fn remove(&mut self, index: usize) -> Value {
        let value = self.items.remove(index);
        self.shrink(weight(&value));
        value
    }
}

impl Drop for ArrayData {
    fn drop(&mut self) {
        self.shrink(self.weight);
    }
}

/// The items are important, and not their place in memory.
impl PartialEq for ArrayData {
    fn eq(&self, other: &Self) -> bool {
        self.elem == other.elem && self.items == other.items
    }
}

fn size_limit() -> Fault {
    format!("an array has more than {MAX_ITEMS} items").into()
}

/// The array argument at a position.
fn array<'a>(args: &'a Args, index: usize) -> Result<&'a ArrayRef> {
    let found = match args.get(index) {
        Some(Value::Array(array)) => return Ok(array),
        Some(other) => other.ty().with_article(),
        None => "na".to_string(),
    };
    Err(format!("{} needs an array, but this value is {found}", args.name).into())
}

/// The first argument, for a function that changes the array.
fn writable<'a>(args: &'a Args) -> Result<RefMut<'a, ArrayData>> {
    let array = array(args, 0)?.borrow_mut();
    match array.access {
        Access::Write => Ok(array),
        Access::Slice => Err("write to an array slice is not supported"
            .to_string()
            .into()),
        Access::ReadOnly => {
            let family = array.elem.ty().name();
            Err(format!("the array {family}.all is read-only").into())
        }
    }
}

/// Finds the item for the index argument at a position. `end` is the first index that is too large.
///
/// Only version 6 accepts a negative index, and -1 is then the last item (migration guide to
/// version 6, section "Negative indices in arrays").
fn position(cx: &Cx, args: &Args, param: usize, size: usize, end: usize) -> Result<usize> {
    let index = args.get(param).and_then(Value::as_int);
    let found = index.and_then(|index| match usize::try_from(index) {
        Ok(index) => Some(index).filter(|index| *index < end),
        Err(_) if cx.env.version() < 6 => None,
        Err(_) => size.checked_sub(usize::try_from(index.unsigned_abs()).ok()?),
    });
    found.ok_or_else(|| {
        let index = index.map_or("na".to_string(), |index| index.to_string());
        let name = args.name;
        let items = count_text(size);
        format!("the index {index} of {name} is out of range, because the array has {items}").into()
    })
}

fn count_text(size: usize) -> String {
    let noun = if size == 1 { "item" } else { "items" };
    format!("{size} {noun}")
}

/// Counts the items that move when an item before them comes or goes. This is much faster than an
/// expression.
fn count_moves(cx: &mut Cx, moved: usize) {
    cx.work += moved as u64 / 8;
}

/// Reads all items of the first argument.
fn read(cx: &mut Cx, args: &Args) -> Result<(ElemType, Vec<Value>)> {
    let array = array(args, 0)?.borrow();
    cx.work += array.items.len() as u64;
    Ok((array.elem, array.items.clone()))
}

fn make(cx: &Cx, elem: ElemType, access: Access, items: Vec<Value>) -> Result {
    let array = ArrayData::new(&cx.env.market.heap, elem, access, items)?;
    Ok(Value::Array(array))
}

/// An array of strings, for `str.split`.
pub(super) fn of_texts<'a>(cx: &mut Cx, texts: impl Iterator<Item = &'a str>) -> Result {
    // One more than the limit is sufficient to find the error.
    let items: Vec<Value> = texts.take(MAX_ITEMS + 1).map(Value::str).collect();
    cx.work += items.len() as u64;
    make(cx, ElemType::Str, Access::Write, items)
}

const fn array_of(name: &'static str, items: Items) -> Param {
    Param::new(name, Kind::Array(items))
}

/// The arrays that a parameter accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Items {
    Any,
    Numbers,
    NumbersOrTexts,
}

impl Items {
    pub fn accepts(self, elem: ElemType) -> bool {
        let is_number = matches!(elem, ElemType::Int | ElemType::Float);
        match self {
            Self::Any => true,
            Self::Numbers => is_number,
            Self::NumbersOrTexts => is_number || elem == ElemType::Str,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Any => "an array",
            Self::Numbers => "an array of numbers",
            Self::NumbersOrTexts => "an array of numbers or strings",
        }
    }
}

const ID: Param = array_of("id", Items::Any);
const NUMBERS: Param = array_of("id", Items::Numbers);
const INDEX: Param = Param::new("index", Kind::Num);
const VALUE: Param = Param::new("value", Kind::Item);

/// `array.new_float`, which is also the function for `array.new<float>`.
macro_rules! new {
    ($name:literal, $elem:expr) => {
        Builtin::series(
            $name,
            &[
                Param::optional("size", Kind::Num),
                Param::optional("initial_value", Kind::Elem($elem)),
            ],
            Ret::Array($elem),
            |cx, args| {
                let size = match args.get(0) {
                    Some(_) => args.count(0, "size", 0)?,
                    None => 0,
                };
                if size > MAX_ITEMS {
                    return Err(size_limit());
                }
                cx.work += size as u64;
                let item = $elem.item(args.value(1), cx.env.version())?;
                make(cx, $elem, Access::Write, vec![item; size])
            },
        )
    };
}

/// `array.from` for one type of items.
macro_rules! from {
    ($elem:expr) => {
        Builtin::series(
            "array.from",
            &[Param::new("arg0", Kind::Elem($elem))],
            Ret::ArrayFrom($elem),
            |cx, args| {
                let version = cx.env.version();
                let items = (0..args.values.len()).map(|index| {
                    let value = args.value(index);
                    $elem.item(value, version)
                });
                let items = items.collect::<Result<Vec<Value>>>()?;
                make(cx, $elem, Access::Write, items)
            },
        )
        .variadic()
    };
}

pub static FUNCTIONS: &[Builtin] = &[
    new!("array.new_int", ElemType::Int),
    new!("array.new_float", ElemType::Float),
    new!("array.new_bool", ElemType::Bool),
    new!("array.new_string", ElemType::Str),
    new!("array.new_color", ElemType::Color),
    new!("array.new_line", ElemType::Line),
    new!("array.new_label", ElemType::Label),
    new!("array.new_box", ElemType::Box),
    // The array of integers must be before the array of floats, which also accepts integers.
    from!(ElemType::Int),
    from!(ElemType::Float),
    from!(ElemType::Bool),
    from!(ElemType::Str),
    from!(ElemType::Color),
    from!(ElemType::Line),
    from!(ElemType::Label),
    from!(ElemType::Box),
    Builtin::series("array.push", &[ID, VALUE], Ret::Void, |cx, args| {
        let mut array = writable(args)?;
        let item = array.elem.item(args.value(1), cx.env.version())?;
        let end = array.items.len();
        array.insert(end, item)?;
        Ok(Value::Na)
    }),
    Builtin::series("array.pop", &[ID], Ret::Item, |_, args| {
        let mut array = writable(args)?;
        let last = last_index(&array, args)?;
        Ok(array.remove(last))
    }),
    Builtin::series("array.shift", &[ID], Ret::Item, |cx, args| {
        let mut array = writable(args)?;
        count_moves(cx, last_index(&array, args)?);
        Ok(array.remove(0))
    }),
    Builtin::series("array.unshift", &[ID, VALUE], Ret::Void, |cx, args| {
        let mut array = writable(args)?;
        count_moves(cx, array.items.len());
        let item = array.elem.item(args.value(1), cx.env.version())?;
        array.insert(0, item)?;
        Ok(Value::Na)
    }),
    Builtin::series("array.get", &[ID, INDEX], Ret::Item, |cx, args| {
        let array = array(args, 0)?.borrow();
        let size = array.items.len();
        let index = position(cx, args, 1, size, size)?;
        Ok(array.items[index].clone())
    }),
    Builtin::series("array.set", &[ID, INDEX, VALUE], Ret::Void, |cx, args| {
        let mut array = writable(args)?;
        let size = array.items.len();
        let index = position(cx, args, 1, size, size)?;
        let item = array.elem.item(args.value(2), cx.env.version())?;
        array.replace(index, item)?;
        Ok(Value::Na)
    }),
    Builtin::series("array.size", &[ID], Ret::Int, |_, args| {
        Ok(Value::Int(array(args, 0)?.borrow().items.len() as i64))
    }),
    Builtin::series("array.clear", &[ID], Ret::Void, |_, args| {
        let mut array = writable(args)?;
        array.items.clear();
        let weight = array.weight;
        array.shrink(weight);
        Ok(Value::Na)
    }),
    Builtin::series(
        "array.insert",
        &[ID, INDEX, VALUE],
        Ret::Void,
        |cx, args| {
            let mut array = writable(args)?;
            let size = array.items.len();
            // The index after the last item adds an item at the end. If not, an insert into an
            // empty array is not possible.
            let index = position(cx, args, 1, size, size + 1)?;
            count_moves(cx, size - index);
            let item = array.elem.item(args.value(2), cx.env.version())?;
            array.insert(index, item)?;
            Ok(Value::Na)
        },
    ),
    Builtin::series("array.remove", &[ID, INDEX], Ret::Item, |cx, args| {
        let mut array = writable(args)?;
        let size = array.items.len();
        let index = position(cx, args, 1, size, size)?;
        count_moves(cx, size - index);
        Ok(array.remove(index))
    }),
    Builtin::series("array.includes", &[ID, VALUE], Ret::Bool, |cx, args| {
        Ok(Value::Bool(find(cx, args)?.is_some()))
    }),
    Builtin::series("array.indexof", &[ID, VALUE], Ret::Int, |cx, args| {
        let index = find(cx, args)?;
        Ok(Value::Int(index.map_or(-1, |index| index as i64)))
    }),
    Builtin::series("array.first", &[ID], Ret::Item, |_, args| {
        let array = array(args, 0)?.borrow();
        last_index(&array, args)?;
        Ok(array.items[0].clone())
    }),
    Builtin::series("array.last", &[ID], Ret::Item, |_, args| {
        let array = array(args, 0)?.borrow();
        let last = last_index(&array, args)?;
        Ok(array.items[last].clone())
    }),
    // These four functions ignore the items that are `na`. The result is `na` if no item is a
    // number (user manual, page "Arrays", section "Calculations on arrays").
    Builtin::series("array.sum", &[NUMBERS], Ret::Item, |cx, args| {
        let (elem, items) = read(cx, args)?;
        Ok(sum(elem, &items))
    }),
    Builtin::series("array.avg", &[NUMBERS], Ret::Float, |cx, args| {
        let (_, items) = read(cx, args)?;
        let count = items.iter().filter(|item| !item.is_na()).count();
        let sum = sum(ElemType::Float, &items).as_f64();
        Ok(Value::num(sum / count as f64))
    }),
    Builtin::series("array.min", &[NUMBERS, NTH], Ret::Item, |cx, args| {
        extreme(cx, args, Ordering::Less)
    }),
    Builtin::series("array.max", &[NUMBERS, NTH], Ret::Item, |cx, args| {
        extreme(cx, args, Ordering::Greater)
    }),
    Builtin::series(
        "array.sort",
        &[
            array_of("id", Items::NumbersOrTexts),
            Param::optional("order", Kind::Member("order")),
        ],
        Ret::Void,
        |cx, args| {
            let is_descending = args.text(1).as_deref() == Some("descending");
            let mut array = writable(args)?;
            count_sort(cx, array.weight);
            array.items.sort_by(order);
            if is_descending {
                array.items.reverse();
            }
            Ok(Value::Na)
        },
    ),
    Builtin::series("array.reverse", &[ID], Ret::Void, |cx, args| {
        let mut array = writable(args)?;
        count_moves(cx, array.items.len());
        array.items.reverse();
        Ok(Value::Na)
    }),
    Builtin::series(
        "array.join",
        &[
            array_of("id", Items::NumbersOrTexts),
            Param::new("separator", Kind::Str),
        ],
        Ret::Str,
        |cx, args| {
            let (_, items) = read(cx, args)?;
            let separator = args.text(1).unwrap_or_default();
            text::join(&items, &separator)
        },
    ),
    // A slice shares its items with its source in Pine Script. Here it is a copy.
    Builtin::series(
        "array.slice",
        &[
            ID,
            Param::new("index_from", Kind::Num),
            Param::new("index_to", Kind::Num),
        ],
        Ret::First,
        |cx, args| {
            let array = array(args, 0)?.borrow();
            let range = range(args, 1, array.items.len(), false)?;
            cx.work += range.len() as u64;
            let items = array.items[range].to_vec();
            make(cx, array.elem, Access::Slice, items)
        },
    ),
    Builtin::series(
        "array.concat",
        &[array_of("id1", Items::Any), array_of("id2", Items::Any)],
        Ret::First,
        |cx, args| {
            // The two arguments can be the same array, so this copy is necessary.
            let other = array(args, 1)?.borrow().items.clone();
            cx.work += other.len() as u64;
            let version = cx.env.version();
            let mut array = writable(args)?;
            let elem = array.elem;
            let items = other.into_iter().map(|item| elem.item(item, version));
            array.append(items.collect::<Result<Vec<Value>>>()?)?;
            drop(array);
            Ok(args.value(0))
        },
    ),
    Builtin::series("array.copy", &[ID], Ret::First, |cx, args| {
        let (elem, items) = read(cx, args)?;
        make(cx, elem, Access::Write, items)
    }),
    Builtin::series(
        "array.fill",
        &[
            ID,
            VALUE,
            Param::optional("index_from", Kind::Num),
            Param::optional("index_to", Kind::Num),
        ],
        Ret::Void,
        |cx, args| {
            let mut array = writable(args)?;
            let range = range(args, 2, array.items.len(), true)?;
            cx.work += range.len() as u64;
            let item = array.elem.item(args.value(1), cx.env.version())?;
            for index in range {
                array.replace(index, item.clone())?;
            }
            Ok(Value::Na)
        },
    ),
];

const NTH: Param = Param::optional("nth", Kind::Num);

/// The index of the last item, or an error for an empty array.
fn last_index(array: &ArrayData, args: &Args) -> Result<usize> {
    let last = array.items.len().checked_sub(1);
    last.ok_or_else(|| format!("{} cannot read an empty array", args.name).into())
}

/// The items from the argument at `first` up to the argument after it. An argument that is not
/// there, or `na`, is the start or the end of the array.
fn range(
    args: &Args,
    first: usize,
    size: usize,
    can_be_empty: bool,
) -> Result<std::ops::Range<usize>> {
    let bound = |param: usize, default: usize| {
        let value = args.get(param).and_then(Value::as_int);
        value.unwrap_or(default as i64)
    };
    let (from, to) = (bound(first, 0), bound(first + 1, size));
    let is_correct = 0 <= from && to <= size as i64 && (from < to || (from == to && can_be_empty));
    if !is_correct {
        let (name, items) = (args.name, count_text(size));
        let message =
            format!("{name} cannot use the indexes {from} to {to}, because the array has {items}");
        return Err(message.into());
    }
    Ok(from as usize..to as usize)
}

/// The position of the first item that is equal to the second argument. `na` is not equal to `na`.
fn find(cx: &mut Cx, args: &Args) -> Result<Option<usize>> {
    let array = array(args, 0)?.borrow();
    let value = args.value(1);
    let is_equal = |item: &Value| compare(BinOp::Eq, item, &value) == Some(true);
    let index = array.items.iter().position(is_equal);
    // A comparison of two long strings is much work.
    cx.work += index.unwrap_or(array.items.len()) as u64 * (1 + value.text_work());
    Ok(index)
}

fn sum(elem: ElemType, items: &[Value]) -> Value {
    let mut numbers = items.iter().filter(|item| !item.is_na()).peekable();
    if numbers.peek().is_none() {
        return Value::Na;
    }
    if elem == ElemType::Int {
        let mut total = Some(0i64);
        for item in numbers.clone() {
            total = total.zip(item.as_int()).and_then(|(a, b)| a.checked_add(b));
        }
        if let Some(total) = total {
            return Value::Int(total);
        }
    }
    Value::num(numbers.map(Value::as_f64).sum())
}

/// The smallest or the largest number, or the one at the position `nth` after it.
fn extreme(cx: &mut Cx, args: &Args, first: Ordering) -> Result {
    let nth = match args.get(1) {
        Some(_) => args.count(1, "position", 0)?,
        None => 0,
    };
    let (_, mut items) = read(cx, args)?;
    items.retain(|item| !item.is_na());
    if nth == 0 {
        let best = items.into_iter().reduce(|best, item| {
            let is_better = order(&item, &best) == first;
            if is_better { item } else { best }
        });
        return Ok(best.unwrap_or(Value::Na));
    }
    count_sort(cx, items.len());
    items.sort_by(order);
    if first == Ordering::Greater {
        items.reverse();
    }
    Ok(items.get(nth).cloned().unwrap_or(Value::Na))
}

fn count_sort(cx: &mut Cx, size: usize) {
    cx.work += size as u64 * u64::from(size.checked_ilog2().unwrap_or(0) + 1);
}

/// The ascending order. `na` and an empty string are at the end (user manual, page "Arrays",
/// section "Sorting"). The order of strings is the order of their Unicode values.
fn order(a: &Value, b: &Value) -> Ordering {
    let is_empty = |value: &Value| match value {
        Value::Str(text) => text.is_empty(),
        value => value.is_na(),
    };
    is_empty(a).cmp(&is_empty(b)).then_with(|| match (a, b) {
        (Value::Int(a), Value::Int(b)) => a.cmp(b),
        (Value::Str(a), Value::Str(b)) => a.cmp(b),
        _ => a
            .as_f64()
            .partial_cmp(&b.as_f64())
            .unwrap_or(Ordering::Equal),
    })
}

#[cfg(test)]
mod tests {
    use study_core::{BarSeries, TimeFrame};

    use super::*;
    use crate::builtins::State;
    use crate::builtins::functions;
    use crate::builtins::vars::{Env, Market};
    use Value::{Bool, Float, Int, Na};

    /// Runs the functions on arrays of one version.
    struct Lab {
        market: Market<'static>,
    }

    impl Lab {
        fn new(version: u32) -> Self {
            let series = Box::leak(Box::new(BarSeries {
                symbol: String::new(),
                timeframe: TimeFrame::Day,
                bars: Vec::new(),
            }));
            Self {
                market: Market::new(series, 0.01, version),
            }
        }

        fn array(&self, elem: ElemType, items: &[Value]) -> Value {
            let array = ArrayData::new(&self.market.heap, elem, Access::Write, items.to_vec());
            Value::Array(array.unwrap())
        }

        fn ints(&self, items: &[i64]) -> Value {
            let items: Vec<Value> = items.iter().copied().map(Int).collect();
            self.array(ElemType::Int, &items)
        }

        fn call(&self, name: &str, args: &[&Value]) -> std::result::Result<Value, String> {
            let builtin = functions(name).expect(name)[0];
            let super::super::Action::Series(run) = builtin.action else {
                panic!("{name}");
            };
            let env = Env {
                market: &self.market,
                bar: 0,
            };
            let mut state = State::default();
            let count = builtin.params.len().max(args.len());
            let values: Vec<_> = (0..count).map(|i| args.get(i).copied().cloned()).collect();
            let args = Args {
                name: builtin.name,
                values: &values,
            };
            run(&mut Cx::new(env, &mut state), &args).map_err(|fault| fault.message)
        }

        #[track_caller]
        fn ok(&self, name: &str, args: &[&Value]) -> Value {
            self.call(name, args)
                .unwrap_or_else(|error| panic!("{name}: {error}"))
        }

        #[track_caller]
        fn error(&self, name: &str, args: &[&Value], expected: &str) {
            assert_eq!(self.call(name, args), Err(expected.to_string()), "{name}");
        }
    }

    fn items(array: &Value) -> Vec<Value> {
        match array {
            Value::Array(array) => array.borrow().items().to_vec(),
            other => panic!("{other:?}"),
        }
    }

    fn ints(items: &[i64]) -> Vec<Value> {
        items.iter().copied().map(Int).collect()
    }

    #[test]
    fn a_new_array_has_equal_items() {
        let lab = Lab::new(6);
        assert_eq!(items(&lab.ok("array.new_float", &[])), []);
        assert_eq!(items(&lab.ok("array.new_float", &[&Int(2)])), [Na, Na]);
        let array = lab.ok("array.new_float", &[&Int(1), &Int(7)]);
        assert_eq!(items(&array), [Float(7.0)]);
        // Version 6 has no bool that is `na`.
        let bools = lab.ok("array.new_bool", &[&Int(1)]);
        assert_eq!(items(&bools), [Bool(false)]);
        assert_eq!(items(&Lab::new(5).ok("array.new_bool", &[&Int(1)])), [Na]);
        let message = "the size of array.new_int must be 0 or more, but it is -1";
        lab.error("array.new_int", &[&Int(-1)], message);
    }

    #[test]
    fn items_come_and_go_at_both_ends() {
        let lab = Lab::new(6);
        let array = lab.ints(&[]);
        lab.ok("array.push", &[&array, &Int(2)]);
        lab.ok("array.push", &[&array, &Int(3)]);
        lab.ok("array.unshift", &[&array, &Int(1)]);
        assert_eq!(items(&array), ints(&[1, 2, 3]));
        assert_eq!(lab.ok("array.size", &[&array]), Int(3));
        assert_eq!(lab.ok("array.first", &[&array]), Int(1));
        assert_eq!(lab.ok("array.last", &[&array]), Int(3));
        assert_eq!(lab.ok("array.pop", &[&array]), Int(3));
        assert_eq!(lab.ok("array.shift", &[&array]), Int(1));
        assert_eq!(items(&array), ints(&[2]));
        lab.ok("array.clear", &[&array]);
        assert_eq!(lab.ok("array.size", &[&array]), Int(0));
    }

    #[test]
    fn an_empty_array_has_no_first_and_no_last_item() {
        let lab = Lab::new(6);
        for name in ["array.pop", "array.shift", "array.first", "array.last"] {
            let message = format!("{name} cannot read an empty array");
            lab.error(name, &[&lab.ints(&[])], &message);
        }
    }

    #[test]
    fn a_negative_index_counts_from_the_end_in_version_6() {
        let lab = Lab::new(6);
        let array = lab.ints(&[1, 2, 3]);
        assert_eq!(lab.ok("array.get", &[&array, &Int(-1)]), Int(3));
        lab.ok("array.set", &[&array, &Int(-3), &Int(9)]);
        assert_eq!(items(&array), ints(&[9, 2, 3]));
        // The new item is before the item that had the index.
        lab.ok("array.insert", &[&array, &Int(-1), &Int(5)]);
        assert_eq!(items(&array), ints(&[9, 2, 5, 3]));
        assert_eq!(lab.ok("array.remove", &[&array, &Int(-4)]), Int(9));
        let text = |index: &str| {
            format!("the index {index} of array.get is out of range, because the array has 3 items")
        };
        lab.error("array.get", &[&array, &Int(3)], &text("3"));
        lab.error("array.get", &[&array, &Int(-4)], &text("-4"));
        lab.error("array.get", &[&array, &Na], &text("na"));
        let lab = Lab::new(5);
        let array = lab.ints(&[1, 2, 3]);
        lab.error("array.get", &[&array, &Int(-1)], &text("-1"));
    }

    #[test]
    fn an_insert_can_be_after_the_last_item() {
        let lab = Lab::new(5);
        let array = lab.ints(&[]);
        lab.ok("array.insert", &[&array, &Int(0), &Int(1)]);
        lab.ok("array.insert", &[&array, &Int(1), &Int(2)]);
        assert_eq!(items(&array), ints(&[1, 2]));
        let message = "the index 3 of array.insert is out of range, because the array has 2 items";
        lab.error("array.insert", &[&array, &Int(3), &Int(4)], message);
    }

    #[test]
    fn a_calculation_ignores_na() {
        let lab = Lab::new(6);
        let array = lab.array(ElemType::Float, &[Na, Float(1.0), Float(4.0)]);
        for (name, expected) in [
            ("array.sum", 5.0),
            ("array.avg", 2.5),
            ("array.min", 1.0),
            ("array.max", 4.0),
        ] {
            assert_eq!(lab.ok(name, &[&array]), Float(expected), "{name}");
            assert_eq!(lab.ok(name, &[&lab.ints(&[])]), Na, "{name}");
            let empty = lab.array(ElemType::Float, &[Na]);
            assert_eq!(lab.ok(name, &[&empty]), Na, "{name}");
        }
        assert_eq!(lab.ok("array.sum", &[&lab.ints(&[7])]), Int(7));
        assert_eq!(lab.ok("array.avg", &[&lab.ints(&[1, 2])]), Float(1.5));
    }

    #[test]
    fn min_and_max_accept_a_position() {
        // The examples of the reference manual.
        let lab = Lab::new(5);
        let array = lab.ints(&[5, -2, 0, 9, 1]);
        assert_eq!(lab.ok("array.min", &[&array, &Int(1)]), Int(0));
        assert_eq!(lab.ok("array.max", &[&array, &Int(2)]), Int(1));
        assert_eq!(lab.ok("array.max", &[&array, &Int(5)]), Na);
    }

    #[test]
    fn a_sort_puts_na_at_the_end_of_the_ascending_order() {
        let lab = Lab::new(6);
        let array = lab.array(ElemType::Int, &[Int(3), Na, Int(1), Int(2)]);
        lab.ok("array.sort", &[&array]);
        assert_eq!(items(&array), [Int(1), Int(2), Int(3), Na]);
        lab.ok("array.sort", &[&array, &Value::str("descending")]);
        assert_eq!(items(&array), [Na, Int(3), Int(2), Int(1)]);
        let texts = ["b", "", "B", "a"].map(Value::str);
        let array = lab.array(ElemType::Str, &texts);
        lab.ok("array.sort", &[&array, &Value::str("ascending")]);
        assert_eq!(items(&array), ["B", "a", "b", ""].map(Value::str));
        for size in [&[][..], &[1]] {
            let array = lab.ints(size);
            lab.ok("array.sort", &[&array]);
            assert_eq!(items(&array), ints(size));
        }
    }

    #[test]
    fn a_search_gives_the_first_position() {
        let lab = Lab::new(6);
        let array = lab.ints(&[4, 5, 5]);
        assert_eq!(lab.ok("array.indexof", &[&array, &Int(5)]), Int(1));
        assert_eq!(lab.ok("array.indexof", &[&array, &Int(6)]), Int(-1));
        assert_eq!(lab.ok("array.includes", &[&array, &Int(4)]), Bool(true));
        let empty = lab.ints(&[]);
        assert_eq!(lab.ok("array.includes", &[&empty, &Int(4)]), Bool(false));
    }

    #[test]
    fn a_join_uses_the_format_of_tostring() {
        let lab = Lab::new(6);
        let separator = Value::str(", ");
        let join = |array: &Value| lab.ok("array.join", &[array, &separator]);
        let floats = lab.array(ElemType::Float, &[Float(1.5), Float(2.0), Na]);
        assert_eq!(join(&floats), Value::str("1.5, 2, NaN"));
        assert_eq!(join(&lab.ints(&[7])), Value::str("7"));
        assert_eq!(join(&lab.ints(&[])), Value::str(""));
        let long = lab.array(ElemType::Str, &vec![Value::str(&"x".repeat(1000)); 1000]);
        let message = "a string has more than 40960 bytes";
        lab.error("array.join", &[&long, &separator], message);
    }

    #[test]
    fn a_slice_is_a_copy_with_no_write() {
        let lab = Lab::new(6);
        let array = lab.ints(&[1, 2, 3]);
        let slice = lab.ok("array.slice", &[&array, &Int(1), &Int(3)]);
        assert_eq!(items(&slice), ints(&[2, 3]));
        assert_eq!(lab.ok("array.sum", &[&slice]), Int(5));
        let message = "write to an array slice is not supported";
        lab.error("array.push", &[&slice, &Int(1)], message);
        lab.error("array.clear", &[&slice], message);
        lab.error("array.sort", &[&slice], message);
        lab.error("array.concat", &[&slice, &array], message);
        let copy = lab.ok("array.copy", &[&slice]);
        lab.ok("array.push", &[&copy, &Int(4)]);
        assert_eq!(items(&copy), ints(&[2, 3, 4]));
        for (from, to) in [(2, 2), (0, 4), (-1, 2)] {
            let message = format!(
                "array.slice cannot use the indexes {from} to {to}, because the array has 3 items"
            );
            lab.error("array.slice", &[&array, &Int(from), &Int(to)], &message);
        }
    }

    #[test]
    fn a_concat_changes_the_first_array() {
        let lab = Lab::new(6);
        let (a, b) = (lab.ints(&[1]), lab.ints(&[2, 3]));
        let result = lab.ok("array.concat", &[&a, &b]);
        assert_eq!(compare(BinOp::Eq, &result, &a), Some(true));
        assert_eq!(items(&a), ints(&[1, 2, 3]));
        assert_eq!(items(&b), ints(&[2, 3]));
        lab.ok("array.concat", &[&b, &b]);
        assert_eq!(items(&b), ints(&[2, 3, 2, 3]));
    }

    #[test]
    fn a_fill_can_have_a_range() {
        let lab = Lab::new(6);
        let array = lab.ints(&[1, 2, 3]);
        lab.ok("array.fill", &[&array, &Int(0), &Int(1), &Int(2)]);
        assert_eq!(items(&array), ints(&[1, 0, 3]));
        lab.ok("array.fill", &[&array, &Int(7)]);
        assert_eq!(items(&array), ints(&[7, 7, 7]));
        let empty = lab.ints(&[]);
        lab.ok("array.fill", &[&empty, &Int(7)]);
        let message = "array.fill cannot use the indexes 0 to 1, because the array has 0 items";
        lab.error("array.fill", &[&empty, &Int(7), &Int(0), &Int(1)], message);
    }

    #[test]
    fn a_reverse_changes_the_order() {
        let lab = Lab::new(6);
        for (before, after) in [(&[][..], &[][..]), (&[1], &[1]), (&[1, 2, 3], &[3, 2, 1])] {
            let array = lab.ints(before);
            lab.ok("array.reverse", &[&array]);
            assert_eq!(items(&array), ints(after));
        }
    }

    #[test]
    fn a_wrong_item_is_an_error() {
        let lab = Lab::new(6);
        let message = "an array<int> cannot get a string";
        let array = lab.ints(&[1]);
        lab.error("array.push", &[&array, &Value::str("a")], message);
        let message = "an array<int> cannot get a float";
        lab.error("array.set", &[&array, &Int(0), &Float(1.5)], message);
        let message = "array.push needs an array, but this value is na";
        lab.error("array.push", &[&Na, &Int(1)], message);
    }

    #[test]
    fn the_size_of_an_array_has_a_limit() {
        let lab = Lab::new(6);
        let message = "an array has more than 100000 items";
        lab.error("array.new_int", &[&Int(100_001)], message);
        let array = lab.ok("array.new_int", &[&Int(100_000)]);
        lab.error("array.push", &[&array, &Int(1)], message);
        lab.error("array.concat", &[&array, &array], message);
    }

    #[test]
    fn all_arrays_together_have_a_limit() {
        let lab = Lab::new(6);
        let size = Int(100_000);
        let arrays: Vec<Value> = (0..50).map(|_| lab.ok("array.new_int", &[&size])).collect();
        let message = "the arrays of this script use too much memory";
        lab.error("array.new_int", &[&Int(1)], message);
        drop(arrays);
        assert_eq!(lab.market.heap.0.get(), 0);
        let array = lab.ok(
            "array.new_string",
            &[&Int(1), &Value::str(&"x".repeat(1000))],
        );
        assert!(lab.market.heap.0.get() > 40);
        lab.ok("array.pop", &[&array]);
        assert_eq!(lab.market.heap.0.get(), 0);
    }
}
