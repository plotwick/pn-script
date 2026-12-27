//! Pane-anchored tables. Bound both the grid and its text before allocating.
use super::{Action, Args, Builtin, Fault, Kind, Param, Ret};
use crate::objects::ObjectStore;
use crate::output::font_size;
use crate::value::Value;
use study_core::{Color, FontSize, Table, TableCell};

const ID: Param = Param::new("table_id", Kind::Table);
const COL: Param = Param::new("column", Kind::Num);
const ROW: Param = Param::new("row", Kind::Num);
const POSITION: Kind = Kind::Member("position");
const MAX_CELLS: usize = 1024;
const MAX_BYTES: usize = 2048;

fn id(args: &Args) -> Result<u32, Fault> {
    if let Some(Value::Table(id)) = args.get(0) {
        Ok(*id)
    } else {
        Err("the table is na".to_string().into())
    }
}

fn table<'a>(objects: &'a mut ObjectStore, args: &Args) -> Result<&'a mut Table, Fault> {
    objects
        .tables
        .get_mut(id(args)?)
        .ok_or_else(|| "the table no longer exists".to_string().into())
}

fn index(t: &Table, args: &Args, start: usize) -> Result<usize, Fault> {
    let col = args.count(start, "column", 0)?;
    let row = args.count(start + 1, "row", 0)?;
    if col >= t.columns || row >= t.rows {
        return Err(format!("cell ({col}, {row}) is outside this table").into());
    }
    Ok(row * t.columns + col)
}
fn width(args: &Args, i: usize) -> Result<u8, Fault> {
    let width = args.num_or(i, 0.);
    if !(0.0..=16.0).contains(&width) || width.fract() != 0. {
        return Err("a table border needs a whole width from 0 to 16"
            .to_string()
            .into());
    }
    Ok(width as u8)
}
fn text(args: &Args, i: usize) -> Result<String, Fault> {
    let text = args.text(i).unwrap_or_default();
    if text.len() > MAX_BYTES {
        return Err(format!("table text exceeds {MAX_BYTES} bytes").into());
    }
    Ok(text.to_string())
}

pub(super) static FUNCTIONS: &[Builtin] = &[
    Builtin::new(
        "table.new",
        &[
            Param::new("position", POSITION),
            Param::new("columns", Kind::Num),
            Param::new("rows", Kind::Num),
            Param::optional("bgcolor", Kind::Color),
            Param::optional("frame_color", Kind::Color),
            Param::optional("frame_width", Kind::Num),
            Param::optional("border_color", Kind::Color),
            Param::optional("border_width", Kind::Num),
            Param::unsupported("force_overlay", Kind::Cond),
        ],
        Ret::Table,
        Action::Object(|objects, cx, args| {
            let columns = args.count(1, "columns", 1)?;
            let rows = args.count(2, "rows", 1)?;
            if rows.saturating_mul(columns) > MAX_CELLS {
                return Err(format!("a table can have at most {MAX_CELLS} cells").into());
            }
            cx.work += (rows * columns) as u64;
            let table = Table {
                position: text(args, 0)?,
                columns,
                rows,
                cells: vec![None; rows * columns],
                background: args.value(3).as_color(),
                frame: args.value(4).as_color(),
                frame_width: width(args, 5)?,
                border: args.value(6).as_color(),
                border_width: width(args, 7)?,
            };
            Ok(Value::Table(objects.tables.add(table)))
        }),
    ),
    Builtin::new(
        "table.cell",
        &[
            ID,
            COL,
            ROW,
            Param::optional("text", Kind::Str),
            Param::unsupported("width", Kind::Num),
            Param::unsupported("height", Kind::Num),
            Param::optional("text_color", Kind::Color),
            Param::optional("text_halign", Kind::Member("text")),
            Param::unsupported("text_valign", Kind::Member("text")),
            Param::optional("text_size", Kind::Size),
            Param::optional("bgcolor", Kind::Color),
            Param::unsupported("tooltip", Kind::Str),
        ],
        Ret::Void,
        Action::Object(|objects, cx, args| {
            let t = table(objects, args)?;
            let i = index(t, args, 1)?;
            let text = text(args, 3)?;
            cx.work += text.len() as u64;
            let align = args
                .text(7)
                .map_or_else(|| "align_center".into(), |s| s.to_string());
            if !matches!(
                align.as_str(),
                "align_center" | "align_left" | "align_right"
            ) {
                return Err("the table needs horizontal text alignment"
                    .to_string()
                    .into());
            }
            t.cells[i] = Some(TableCell {
                text,
                align,
                size: args.get(9).map_or(FontSize::Medium, font_size),
                text_color: args
                    .get(6)
                    .map_or(Some(Color::rgb(0, 0, 0)), Value::as_color),
                background: args.value(10).as_color(),
            });
            Ok(Value::Na)
        }),
    ),
    Builtin::new(
        "table.cell_set_text",
        &[ID, COL, ROW, Param::new("text", Kind::Str)],
        Ret::Void,
        Action::Object(|objects, cx, args| {
            let t = table(objects, args)?;
            let i = index(t, args, 1)?;
            let cell = t.cells[i]
                .as_mut()
                .ok_or_else(|| "table.cell must create the cell first".to_string())?;
            cell.text = text(args, 3)?;
            cx.work += cell.text.len() as u64;
            Ok(Value::Na)
        }),
    ),
    Builtin::new(
        "table.clear",
        &[
            ID,
            Param::new("start_column", Kind::Num),
            Param::new("start_row", Kind::Num),
            Param::optional("end_column", Kind::Num),
            Param::optional("end_row", Kind::Num),
        ],
        Ret::Void,
        Action::Object(|objects, cx, args| {
            let t = table(objects, args)?;
            let start = index(t, args, 1)?;
            let end = if args.get(3).is_some() || args.get(4).is_some() {
                index(t, args, 3)?
            } else {
                start
            };
            let (left, right) = (start % t.columns, end % t.columns);
            if start > end || left > right {
                return Err("the end of a table range precedes its start"
                    .to_string()
                    .into());
            }
            for row in start / t.columns..=end / t.columns {
                t.cells[row * t.columns + left..=row * t.columns + right].fill(None);
                cx.work += (right - left + 1) as u64;
            }
            Ok(Value::Na)
        }),
    ),
    Builtin::new(
        "table.delete",
        &[ID],
        Ret::Void,
        Action::Object(|objects, _, args| {
            if let Some(Value::Table(id)) = args.get(0) {
                objects.tables.delete(*id);
            }
            Ok(Value::Na)
        }),
    ),
];
