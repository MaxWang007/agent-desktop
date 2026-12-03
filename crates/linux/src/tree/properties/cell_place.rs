//! Where an unnamed table cell sits and what its row says. A toolkit that
//! draws a toggle or an icon in a cell gives the cell no name, so every such
//! cell of a table looks like its twins. The cell's row and column, kept beside
//! the text of the other cells in its row, tell the cells apart and tie the
//! ref to its row: a row that moved no longer matches.

use agent_desktop_core::AdapterError;
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Structure, Value};

use super::liveness::Liveness;
use super::node_read::{
    CHILD_COUNT, NAME, NULL_PATH, call, count_value, deserialize, field, get_one, string_value,
};
use crate::system::PROPERTIES_INTERFACE;
use crate::tree::{AtspiElement, Field};

const TABLE_CELL_INTERFACE: &str = "org.a11y.atspi.TableCell";
const TABLE_INTERFACE: &str = "org.a11y.atspi.Table";

/// The zero-based row and column of a cell that spans one row and one column,
/// and the first text found in the other cells of its row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CellPlace {
    pub(crate) row: u32,
    pub(crate) column: u32,
    pub(crate) row_text: String,
}

pub(in crate::tree) fn is_table_cell(interfaces: &Field<Vec<String>>) -> bool {
    interfaces
        .present()
        .is_some_and(|list| list.iter().any(|entry| entry == TABLE_CELL_INTERFACE))
}

/// The cell's index on one axis, when the platform reports a single-step span.
pub(crate) fn single_index(index: i32, span: i32) -> Option<u32> {
    (span == 1).then(|| u32::try_from(index).ok()).flatten()
}

/// The first non-blank text of the cells in one row, other than the cell at
/// `own_column`, taken in column order.
pub(crate) fn first_row_text<'a>(
    own_column: usize,
    cells: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    cells
        .into_iter()
        .enumerate()
        .filter(|(column, _)| *column != own_column)
        .map(|(_, text)| text.trim())
        .find(|text| !text.is_empty())
        .map(str::to_owned)
}

fn address_of(value: OwnedValue) -> Option<(String, String)> {
    let structure = Structure::try_from(value).ok()?;
    match structure.fields() {
        [Value::Str(bus), Value::ObjectPath(path)]
            if !bus.is_empty() && path.as_str() != NULL_PATH =>
        {
            Some((bus.to_string(), path.to_string()))
        }
        _ => None,
    }
}

async fn read_span(
    connection: &Connection,
    cell: &AtspiElement,
    liveness: Liveness,
) -> Result<Option<(u32, u32)>, AdapterError> {
    let reply = call(
        connection,
        cell,
        TABLE_CELL_INTERFACE,
        "GetRowColumnSpan",
        &(),
    )
    .await;
    let read = field(deserialize::<(i32, i32, i32, i32)>(reply), liveness)?;
    Ok(read.present().and_then(|(row, column, rows, columns)| {
        Some((single_index(*row, *rows)?, single_index(*column, *columns)?))
    }))
}

async fn read_table(
    connection: &Connection,
    cell: &AtspiElement,
    liveness: Liveness,
) -> Result<Option<AtspiElement>, AdapterError> {
    let reply = call(
        connection,
        cell,
        PROPERTIES_INTERFACE,
        "Get",
        &(TABLE_CELL_INTERFACE, "Table"),
    )
    .await;
    let read = field(deserialize::<OwnedValue>(reply), liveness)?;
    Ok(read
        .present()
        .and_then(|value| value.try_clone().ok())
        .and_then(address_of)
        .map(|(bus, path)| AtspiElement::new(bus, path, cell.pid())))
}

async fn read_column_count(
    connection: &Connection,
    table: &AtspiElement,
    liveness: Liveness,
) -> Result<i32, AdapterError> {
    let reply = call(
        connection,
        table,
        PROPERTIES_INTERFACE,
        "Get",
        &(TABLE_INTERFACE, "NColumns"),
    )
    .await;
    let read = field(deserialize::<OwnedValue>(reply), liveness)?;
    Ok(read
        .present()
        .and_then(|value| i32::try_from(value.try_clone().ok()?).ok())
        .unwrap_or(0))
}

async fn read_address(
    connection: &Connection,
    element: &AtspiElement,
    interface: &str,
    method: &str,
    body: &(impl zbus::export::serde::Serialize + zbus::zvariant::DynamicType),
    liveness: Liveness,
) -> Result<Option<AtspiElement>, AdapterError> {
    let reply = call(connection, element, interface, method, body).await;
    let read = field(deserialize::<(String, OwnedObjectPath)>(reply), liveness)?;
    Ok(read
        .present()
        .filter(|(bus, path)| !bus.is_empty() && path.as_str() != NULL_PATH)
        .map(|(bus, path)| AtspiElement::new(bus, path.to_string(), element.pid())))
}

async fn name_text(
    connection: &Connection,
    element: &AtspiElement,
    liveness: Liveness,
) -> Result<String, AdapterError> {
    let name = get_one(connection, element, NAME, string_value, liveness).await?;
    Ok(name.non_blank().cloned().unwrap_or_default())
}

async fn cell_text(
    connection: &Connection,
    cell: &AtspiElement,
    liveness: Liveness,
) -> Result<String, AdapterError> {
    let own = name_text(connection, cell, liveness).await?;
    if !own.trim().is_empty() {
        return Ok(own);
    }
    let children = get_one(connection, cell, CHILD_COUNT, count_value, liveness).await?;
    for index in 0..children.present().copied().unwrap_or(0) {
        let child = read_address(
            connection,
            cell,
            crate::system::ACCESSIBLE_INTERFACE,
            "GetChildAtIndex",
            &(index,),
            liveness,
        )
        .await?;
        let Some(child) = child else { break };
        let text = name_text(connection, &child, liveness).await?;
        if !text.trim().is_empty() {
            return Ok(text);
        }
    }
    Ok(String::new())
}

/// What the table itself says about a row: its description, else the name of
/// its row header. A toolkit that reports neither leaves this empty.
async fn read_row_label(
    connection: &Connection,
    table: &AtspiElement,
    row: i32,
    liveness: Liveness,
) -> Result<Option<String>, AdapterError> {
    let reply = call(
        connection,
        table,
        TABLE_INTERFACE,
        "GetRowDescription",
        &(row,),
    )
    .await;
    let described = field(deserialize::<String>(reply), liveness)?;
    if let Some(text) = described.non_blank() {
        return Ok(Some(text.trim().to_owned()));
    }
    let header = read_address(
        connection,
        table,
        TABLE_INTERFACE,
        "GetRowHeader",
        &(row,),
        liveness,
    )
    .await?;
    let Some(header) = header else {
        return Ok(None);
    };
    let text = cell_text(connection, &header, liveness).await?;
    Ok((!text.trim().is_empty()).then(|| text.trim().to_owned()))
}

/// The place of `cell`, or nothing when the platform does not report a
/// single-step position, its table, or any text in the cell's row.
pub(in crate::tree) async fn read_cell_place(
    connection: &Connection,
    cell: &AtspiElement,
    liveness: Liveness,
) -> Result<Option<CellPlace>, AdapterError> {
    let Some((row, column)) = read_span(connection, cell, liveness).await? else {
        return Ok(None);
    };
    let Some(table) = read_table(connection, cell, liveness).await? else {
        return Ok(None);
    };
    let Ok(table_row) = i32::try_from(row) else {
        return Ok(None);
    };
    if let Some(row_text) = read_row_label(connection, &table, table_row, liveness).await? {
        return Ok(Some(CellPlace {
            row,
            column,
            row_text,
        }));
    }
    let columns = read_column_count(connection, &table, liveness).await?;
    let mut texts = Vec::new();
    for other in 0..columns {
        let text = match (i32::try_from(row), u32::try_from(other) == Ok(column)) {
            (Ok(row), false) => {
                let sibling = read_address(
                    connection,
                    &table,
                    TABLE_INTERFACE,
                    "GetAccessibleAt",
                    &(row, other),
                    liveness,
                )
                .await?;
                match sibling {
                    Some(sibling) => cell_text(connection, &sibling, liveness).await?,
                    None => String::new(),
                }
            }
            _ => String::new(),
        };
        texts.push(text);
    }
    let own_column = usize::try_from(column).unwrap_or(usize::MAX);
    Ok(
        first_row_text(own_column, texts.iter().map(String::as_str)).map(|row_text| CellPlace {
            row,
            column,
            row_text,
        }),
    )
}

#[cfg(test)]
#[path = "cell_place_tests.rs"]
mod tests;
