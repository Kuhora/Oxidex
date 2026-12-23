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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Alter {
    schema: String,
    name: String,
    relation: u32,
    change: Change,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum Change {
    DropTable {
        confirmation: String,
    },
    DropColumn {
        number: i16,
        column: String,
        confirmation: String,
    },
    RenameTable {
        to: String,
    },
    AddColumn {
        name: String,
        kind: String,
        nullable: bool,
    },
    RenameColumn {
        number: i16,
        column: String,
        to: String,
    },
    SetNullable {
        number: i16,
        column: String,
        nullable: bool,
    },
}

fn column_type(kind: &str) -> Result<&'static str, PublicError> {
    match kind {
        "integer" => Ok("integer"),
        "bigint" => Ok("bigint"),
        "text" => Ok("pg_catalog.text"),
        "boolean" => Ok("boolean"),
        _ => Err(InvalidInput),
    }
}

fn literal(value: &str) -> String {
    format!("E'{}'", value.replace('\\', "\\\\").replace('\'', "''"))
}

fn alter(plan: Alter, apply: bool) -> Result<String, PublicError> {
    let oid = plan.relation;
    if oid == 0 {
        return Err(InvalidInput);
    }
    let table = format!("{}.{}", identifier(&plan.schema)?, identifier(&plan.name)?);
    let mut guard = String::new();
    let mut target = |number: i16, column: &str| {
        if number <= 0 {
            return Err(InvalidInput);
        }
        guard = format!(
            "\n      AND EXISTS (SELECT FROM pg_catalog.pg_attribute WHERE attrelid = c.oid AND attnum = {number} AND NOT attisdropped AND attname = {})",
            literal(column)
        );
        identifier(column)
    };
    let drop_table = matches!(plan.change, Change::DropTable { .. });
    let confirmed = |input: &str, expected: &str| {
        if apply {
            input == expected
        } else {
            input.is_empty()
        }
    };
    let action = match plan.change {
        Change::DropTable { confirmation } if confirmed(&confirmation, &plan.name) => {
            format!("DROP TABLE {table} RESTRICT")
        }
        Change::DropColumn {
            number,
            column,
            confirmation,
        } if confirmed(&confirmation, &column) => {
            let name = target(number, &column)?;
            // RESTRICT alone still removes local indexes, constraints and statistics.
            guard.push_str(&format!("\n      AND NOT EXISTS (SELECT FROM pg_catalog.pg_depend d
        WHERE d.refclassid = 'pg_catalog.pg_class'::regclass AND d.refobjid = c.oid AND d.refobjsubid = {number}
          AND d.classid IN ('pg_catalog.pg_class'::regclass, 'pg_catalog.pg_constraint'::regclass,
                           'pg_catalog.pg_statistic_ext'::regclass))"));
            format!("DROP COLUMN {name} RESTRICT")
        }
        Change::RenameTable { to } if to != plan.name => format!("RENAME TO {}", identifier(&to)?),
        Change::AddColumn {
            name,
            kind,
            nullable,
        } => format!(
            "ADD COLUMN {} {}{}",
            identifier(&name)?,
            column_type(&kind)?,
            if nullable { "" } else { " NOT NULL" }
        ),
        Change::RenameColumn { number, column, to } if column != to => format!(
            "RENAME COLUMN {} TO {}",
            target(number, &column)?,
            identifier(&to)?
        ),
        Change::SetNullable {
            number,
            column,
            nullable,
        } => format!(
            "ALTER COLUMN {} {} NOT NULL",
            target(number, &column)?,
            if nullable { "DROP" } else { "SET" }
        ),
        _ => return Err(InvalidInput),
    };
    let statement = if drop_table {
        // DROP resolves the schema name again. Roll back a redirected drop before commit.
        format!(
            "{action};
  IF EXISTS (SELECT FROM pg_catalog.pg_class WHERE oid = {oid}) THEN
    RAISE EXCEPTION USING ERRCODE = 'OX002', MESSAGE = 'Table identity changed';
  END IF"
        )
    } else {
        format!("ALTER TABLE ONLY {table} {action}")
    };
    // Lock and compare catalog identities before altering a possibly stale selection.
    let body = format!("BEGIN
  LOCK TABLE ONLY {table} IN ACCESS EXCLUSIVE MODE;
  IF NOT EXISTS (
    SELECT FROM pg_catalog.pg_class c
    WHERE c.oid = {oid} AND c.oid = pg_catalog.to_regclass({})
      AND c.relkind = 'r' AND c.relpersistence <> 't'
      AND NOT EXISTS (SELECT FROM pg_catalog.pg_inherits WHERE c.oid IN (inhrelid, inhparent)){guard}
  ) THEN
    RAISE EXCEPTION USING ERRCODE = 'OX001', MESSAGE = 'Refresh Explorer';
  END IF;
  {statement};
END;", literal(&table));
    let mut tag = String::from("ox");
    while body.contains(&format!("${tag}$")) {
        tag.push('x');
    }
    Ok(format!(
        "SET TRANSACTION READ WRITE;\nDO ${tag}$\n{body}\n${tag}$ LANGUAGE plpgsql;"
    ))
}

pub(super) fn ddl(request: &[u8], apply: bool) -> Result<String, PublicError> {
    let sql = match serde_json::from_slice::<Table>(request) {
        Ok(table) => create(table)?,
        Err(_) => alter(
            serde_json::from_slice(request).map_err(|_| InvalidInput)?,
            apply,
        )?,
    };
    if sql.len() > oxidex_desktop::protocol::MAX_PREVIEW {
        return Err(PublicError::LimitExceeded);
    }
    Ok(sql)
}

fn create(table: Table) -> Result<String, PublicError> {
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
        let kind = column_type(&column.kind)?;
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
    Ok(sql)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn drop_requires_exact_name_only_on_apply() {
        for (change, name, expected) in [
            (
                json!({"dropTable":{"confirmation":""}}),
                "Orders",
                "DROP TABLE \"public\".\"Orders\" RESTRICT",
            ),
            (
                json!({"dropColumn":{"confirmation":"","column":"Note","number":1}}),
                "Note",
                "DROP COLUMN \"Note\" RESTRICT",
            ),
        ] {
            let mut plan = json!({"schema":"public","name":"Orders","relation":1,"change":change});
            let render = |p: &serde_json::Value, apply| ddl(p.to_string().as_bytes(), apply);
            let preview = render(&plan, false).unwrap();
            assert!(preview.contains(expected));
            assert!(render(&plan, true).is_err());
            let key = if name == "Orders" {
                "dropTable"
            } else {
                "dropColumn"
            };
            plan["change"][key]["confirmation"] = json!(name.to_lowercase());
            assert!(render(&plan, true).is_err());
            plan["change"][key]["confirmation"] = json!(name);
            assert_eq!(render(&plan, true).unwrap(), preview);
        }
    }

    #[test]
    fn designer_alter_guards_and_quotes() {
        let mut plan = json!({"schema":"a","name":"x$ox$","relation":17,"change":{"renameColumn":{"column":"c'\\","number":2,"to":"\";END;--"}}});
        let sql = ddl(plan.to_string().as_bytes(), false).unwrap();
        assert!(sql.contains("DO $oxx$"));
        assert!(sql.contains("c.oid = 17"));
        assert!(sql.contains("attnum = 2"));
        assert!(sql.contains("attname = E'c''\\\\'"));
        assert!(sql.contains("TO \"\"\";END;--\""));
        for change in [
            json!({"renameTable":{"to":"x$ox$"}}),
            json!({"addColumn":{"name":"x","kind":"int;","nullable":true}}),
            json!({"setNullable":{"column":"x","number":0,"nullable":false}}),
            json!({"sql":"ALTER TABLE"}),
        ] {
            plan["change"] = change;
            assert!(ddl(plan.to_string().as_bytes(), false).is_err());
        }
    }

    #[test]
    fn designer_quotes_and_validates() {
        let column = json!({"name":"x","kind":"integer","primary":true,"nullable":false});
        let mut plan = json!({"schema":"a\"b","name":"t\";--","columns":[column]});
        assert!(oxidex_desktop::ipc::check_native_config(plan.to_string().as_bytes()).is_ok());
        let render = |value: &serde_json::Value| ddl(value.to_string().as_bytes(), false);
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
