use oxidex_desktop::ipc::PublicError::{self, InvalidInput};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    schema: String,
    name: String,
    columns: Vec<Column>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Column {
    name: String,
    kind: String,
    nullable: bool,
    primary: bool,
}

fn identifier(name: &str) -> Result<String, PublicError> {
    if name.trim().is_empty() || name.len() > 63 || name.chars().any(char::is_control) {
        return Err(InvalidInput);
    }
    Ok(format!("\"{}\"", name.replace('"', "\"\"")))
}

pub(super) fn ddl(request: &[u8]) -> Result<String, PublicError> {
    let table: Table = serde_json::from_slice(request).map_err(|_| InvalidInput)?;
    if !(1..=64).contains(&table.columns.len()) {
        return Err(InvalidInput);
    }
    let mut names = std::collections::BTreeSet::new();
    let mut definitions = Vec::new();
    let mut keys = Vec::new();
    for column in table.columns {
        let name = identifier(&column.name)?;
        if !names.insert(column.name) || (column.primary && column.nullable) {
            return Err(InvalidInput);
        }
        let kind = match column.kind.as_str() {
            "integer" => "integer",
            "bigint" => "bigint",
            "text" => "pg_catalog.text",
            "boolean" => "boolean",
            _ => return Err(InvalidInput),
        };
        let constraint = if column.nullable { "" } else { " NOT NULL" };
        definitions.push(format!("{name} {kind}{constraint}"));
        if column.primary {
            keys.push(name);
        }
    }
    if keys.len() > 32 {
        return Err(InvalidInput);
    }
    if !keys.is_empty() {
        definitions.push(format!("PRIMARY KEY ({})", keys.join(", ")));
    }
    // One simple-query message gives both statements a single implicit transaction.
    let sql = format!(
        "SET TRANSACTION READ WRITE;\nCREATE TABLE {}.{} (\n  {}\n);",
        identifier(&table.schema)?,
        identifier(&table.name)?,
        definitions.join(",\n  ")
    );
    if sql.len() > oxidex_desktop::protocol::MAX_PREVIEW {
        return Err(PublicError::LimitExceeded);
    }
    Ok(sql)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn designer_quotes_and_validates() {
        let column = json!({"name":"x","kind":"integer","primary":true,"nullable":false});
        let mut plan = json!({"schema":"a\"b","name":"t\";--","columns":[column]});
        assert!(oxidex_desktop::ipc::check_native_config(plan.to_string().as_bytes()).is_ok());
        let render = |value: &serde_json::Value| ddl(value.to_string().as_bytes());
        assert_eq!(
            render(&plan).unwrap(),
            "SET TRANSACTION READ WRITE;\nCREATE TABLE \"a\"\"b\".\"t\"\";--\" (\n  \"x\" integer NOT NULL,\n  PRIMARY KEY (\"x\")\n);"
        );
        for invalid in [
            json!([]),
            json!([column, column]),
            json!(vec![column.clone(); 65]),
        ] {
            plan["columns"] = invalid;
            assert!(render(&plan).is_err());
        }
        for (field, value) in [
            ("name", json!("é".repeat(32))),
            ("name", json!(" ")),
            ("nullable", json!(true)),
            ("kind", json!("text); DROP TABLE x")),
            ("sql", json!("SELECT 1")),
        ] {
            plan["columns"] = json!([column]);
            plan["columns"][0][field] = value;
            assert!(render(&plan).is_err());
        }
    }
}
