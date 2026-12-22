use super::*;
use crate::{ProfileId, SessionManager};

#[test]
fn defaults_and_options_boundaries() {
    let defaults = ExecutionOptions::default();
    assert_eq!(defaults.timeout(), Duration::from_secs(60));
    assert_eq!(
        (
            defaults.max_rows(),
            defaults.max_bytes(),
            defaults.batch_rows()
        ),
        (1000, 16_777_216, 100)
    );
    let valid = Duration::from_secs(1);
    assert!(ExecutionOptions::new(valid, 1, 1, 1).is_ok());
    for (timeout, rows, bytes, batch) in [
        (Duration::ZERO, 1, 1, 1),
        (Duration::MAX, 1, 1, 1),
        (valid, 0, 1, 1),
        (valid, 1, 0, 1),
        (valid, 1, 1, 0),
        (valid, 1, 1, 2),
        (valid, 200, 1, 101),
        (valid, 1001, 1, 1),
        (valid, 1, MAX_BYTES + 1, 1),
        (valid, usize::MAX, usize::MAX, 1),
    ] {
        assert_eq!(
            ExecutionOptions::new(timeout, rows, bytes, batch),
            Err(ExecutionError::InvalidOptions)
        );
    }
}

#[test]
fn batches_and_arrays_reject_inconsistent_shapes() {
    let options = ExecutionOptions::new(Duration::from_secs(1), 2, 1024, 1).unwrap();
    for rows in [
        vec![],
        vec![vec![]],
        vec![vec![Value::Null], vec![Value::Null]],
    ] {
        assert!(matches!(
            RowBatch::new(rows, 1, options),
            Err(ExecutionError::InvalidBatch)
        ));
    }
    let batch = RowBatch::new(vec![vec![]], 0, options).unwrap();
    assert_eq!(batch.rows().len(), 1); // A row set can have zero columns.
    assert!(matches!(
        ArrayValue::new(vec![], vec![Value::Null]),
        Err(ExecutionError::InvalidArray)
    ));
    let overflow = [usize::MAX, 2].map(|length| ArrayDimension {
        lower_bound: 1,
        length,
    });
    assert!(matches!(
        ArrayValue::new(overflow.into(), vec![]),
        Err(ExecutionError::InvalidArray)
    ));
    let dimension = ArrayDimension {
        lower_bound: -2,
        length: 2,
    };
    let array = ArrayValue::new(
        vec![dimension],
        vec![
            Value::Null,
            Value::Undecodable(DecodeIssue::UnsupportedType),
        ],
    )
    .unwrap();
    assert_eq!(array.dimensions(), &[dimension]);
    assert!(matches!(
        array.elements(),
        [Value::Null, Value::Undecodable(_)]
    ));
}

#[test]
fn precision_survives_storage_and_readback() {
    let numeric = "123456789012345678901234567890.000012300";
    let json = r#"{"id":9223372036854775807}"#;
    let bits = 0x7ff8_0000_0000_0001;
    let row = vec![
        Value::BigInt(i64::MAX),
        Value::Numeric(numeric.into()),
        Value::Jsonb(json.into()),
        Value::Float64Bits(bits),
        Value::Float32Bits((-0.0_f32).to_bits()),
        Value::Timestamp(Temporal::Finite(-1)),
        Value::TimestampTz(Temporal::PositiveInfinity),
    ];
    let batch = RowBatch::new(vec![row], 7, ExecutionOptions::default()).unwrap();
    assert!(matches!(batch.rows()[0].as_slice(), [
        Value::BigInt(i64::MAX), Value::Numeric(n), Value::Jsonb(j),
        Value::Float64Bits(f), Value::Float32Bits(z),
        Value::Timestamp(Temporal::Finite(-1)), Value::TimestampTz(Temporal::PositiveInfinity),
    ] if n == numeric && j == json && *f == bits && *z == 0x8000_0000));
}

#[test]
fn modes_and_partial_results_are_distinct_and_diagnostics_are_redacted() {
    let id = NonZeroU64::MIN;
    let marker = "private_marker";
    let request = ExecutionRequest {
        request_id: RequestId(id),
        session_id: SessionManager::default()
            .create_session(ProfileId::new())
            .unwrap(),
        sql: Sql::Statement {
            sql: marker.into(),
            parameters: vec![Value::Text(marker.into())],
        },
        options: ExecutionOptions::default(),
    };
    assert_eq!(request.sql.mode(), ExecutionMode::Statement);
    assert_eq!(Sql::Script(marker.into()).mode(), ExecutionMode::Script);
    assert!(!format!("{request:#?} {:?}", Sql::Script(marker.into())).contains(marker));
    let statement_columns = ResultColumns::Statement(vec![StatementColumn {
        name: ColumnName(marker.into()),
        data_type: PgType {
            oid: 12,
            name: ColumnName(marker.into()),
            schema: ColumnName(marker.into()),
        },
        type_modifier: -1,
        table_oid: None,
        column_id: None,
    }]);
    assert!(!format!("{statement_columns:#?}").contains(marker));
    let kinds = [
        ExecutionEventKind::Started,
        ExecutionEventKind::Described {
            command: CommandIndex(0),
            columns: ResultColumns::Script(vec![ScriptColumn {
                name: ColumnName(marker.into()),
                oid: 25,
                type_modifier: -1,
                builtin_type: Some("text".into()),
            }]),
        },
        ExecutionEventKind::CommandComplete {
            command: CommandIndex(0),
            completion: CommandCompletion {
                driver_count: Some(0),
            },
        },
        ExecutionEventKind::Described {
            command: CommandIndex(1),
            columns: ResultColumns::Script(vec![ScriptColumn {
                name: ColumnName(marker.into()),
                oid: 25,
                type_modifier: -1,
                builtin_type: Some("text".into()),
            }]),
        },
        ExecutionEventKind::Batch {
            command: CommandIndex(1),
            rows: RowBatch::new(
                vec![vec![Value::ScriptField(marker.into())]],
                1,
                request.options,
            )
            .unwrap(),
        },
        ExecutionEventKind::Truncated {
            command: CommandIndex(1),
            reason: Truncation::RowBudget,
        },
        ExecutionEventKind::CancelRequested(CancelOrigin::User),
        ExecutionEventKind::Terminal(ExecutionOutcome::Unknown(
            UnknownReason::CancellationUnconfirmed,
        )),
    ];
    for kind in kinds {
        let event = ExecutionEvent {
            query_id: QueryId(id),
            request_id: request.request_id,
            kind,
        };
        assert!(!format!("{event:#?}").contains(marker));
    }
    assert_ne!(
        ExecutionOutcome::Cancelled,
        ExecutionOutcome::Unknown(UnknownReason::CancellationUnconfirmed)
    );
    let ambiguous = Value::UnverifiedText {
        format: TextFormat::Script,
        bytes: marker.into(),
    };
    assert_eq!(format!("{ambiguous:?}"), "Value { .. }");
    let error = ExecutionError::ServerRejected(SqlState::parse(marker));
    assert!(std::error::Error::source(&error).is_none());
    assert!(!format!("{error} {error:?} {:?}", Temporal::Finite(marker)).contains(marker));
}

use bytes::BytesMut;
use tokio_postgres::types::{ToSql, Type};

fn encoded(value: &Value, ty: &Type) -> Vec<u8> {
    let mut buf = BytesMut::new();
    codec::Parameter(value)
        .to_sql_checked(ty, &mut buf)
        .unwrap();
    buf.to_vec()
}

#[test]
fn sqlstate_allows_only_five_uppercase_ascii_digits_or_letters() {
    for code in ["22P02", "42501", "P0001"] {
        assert_eq!(SqlState::parse(code).unwrap().code(), code);
    }
    for code in ["", "12", "abcde", "22P02\n", "💬1", "12-34", "secret"] {
        assert_eq!(SqlState::parse(code), None);
    }
}

#[test]
fn numeric_handles_sparse_groups_scale_and_special_values_exactly() {
    assert_eq!(
        numeric::decode(&[0, 0, 0, 0, 0xd0, 0, 0, 32]).unwrap(),
        "Infinity"
    );
    for text in [
        "NaN",
        "Infinity",
        "-Infinity",
        "-0.00001",
        "0",
        "1.000000",
        "123456789012345678901234567890.000012300",
        "-9999.9999",
    ] {
        let bytes = encoded(&Value::Numeric(text.into()), &Type::NUMERIC);
        assert_eq!(numeric::decode(&bytes).unwrap(), text);
    }
    assert_eq!(
        numeric::decode(&[0, 1, 255, 254, 0, 0, 0, 9, 0, 1]).unwrap(),
        "0.000000010"
    );
    assert_eq!(numeric::decode(&[0, 0, 0, 0, 0, 0, 0, 3]).unwrap(), "0.000");
    for invalid in [
        &[0, 0, 0][..],
        &[0, 1, 0, 0, 0, 0, 0, 0],
        &[0, 1, 0, 0, 0, 0, 0, 0, 39, 16],
        &[0, 0, 0, 0, 0x80, 0, 0, 0],
        &[0, 0, 0, 0, 0, 0, 64, 0],
        &[0, 1, 255, 255, 0, 0, 0, 1, 0, 1],
        &[0, 1, 0, 0, 0xc0, 0, 0, 0, 0, 0],
    ] {
        assert!(numeric::decode(invalid).is_err());
    }
}

fn matrix() -> Value {
    Value::Array(
        ArrayValue::new(
            vec![
                ArrayDimension {
                    length: 2,
                    lower_bound: -1,
                },
                ArrayDimension {
                    length: 2,
                    lower_bound: 3,
                },
            ],
            vec![
                Value::Int32(1),
                Value::Null,
                Value::Int32(-2),
                Value::Int32(0),
            ],
        )
        .unwrap(),
    )
}

#[test]
fn exact_binary_binding_and_decoding() {
    for (ty, value) in [
        (Type::BOOL, Value::Bool(true)),
        (Type::INT2, Value::Int16(i16::MIN)),
        (Type::INT4, Value::Int32(-99)),
        (Type::INT8, Value::BigInt(i64::MAX)),
        (
            Type::FLOAT4,
            Value::Float32Bits(f32::NEG_INFINITY.to_bits()),
        ),
        (Type::FLOAT8, Value::Float64Bits(0x7ff80000000000ab)),
        (Type::TEXT, Value::Text("ascii".into())),
        (Type::UUID, Value::Uuid([0xab; 16])),
        (Type::BYTEA, Value::Bytea(vec![0, 255, 1])),
        (Type::JSON, Value::Json("[9007199254740993]".into())),
        (Type::JSONB, Value::Jsonb("null".into())),
        (Type::DATE, Value::Date(Temporal::NegativeInfinity)),
        (Type::TIMESTAMP, Value::Timestamp(Temporal::Finite(-123456))),
        (
            Type::TIMESTAMPTZ,
            Value::TimestampTz(Temporal::PositiveInfinity),
        ),
        (Type::INT4_ARRAY, matrix()),
        (
            Type::INT4_ARRAY,
            Value::Array(ArrayValue::new(vec![], vec![]).unwrap()),
        ),
    ] {
        let bytes = encoded(&value, &ty);
        assert_eq!(codec::decode(&ty, &bytes, &mut 1024).unwrap(), value);
    }
    let utf8 = encoded(&Value::Text("é雪".into()), &Type::TEXT);
    assert_eq!(
        codec::decode(&Type::TEXT, &utf8, &mut 1024).unwrap(),
        Value::UnverifiedText {
            format: TextFormat::Text,
            bytes: utf8
        }
    );
    assert_eq!(
        encoded(&Value::Int32(0x12345678), &Type::INT4),
        [0x12, 0x34, 0x56, 0x78]
    );
}

#[test]
fn parameters_refuse_invalid_and_lossy_conversions() {
    for (ty, value) in [
        (Type::INT4, Value::BigInt(1)),
        (Type::TEXT, Value::ScriptField("x".into())),
        (Type::TEXT, Value::Text("a\0b".into())),
        (Type::INT8_ARRAY, matrix()),
        (
            Type::TIMESTAMP,
            Value::Timestamp(Temporal::Finite(i64::MAX)),
        ),
        (Type::DATE, Value::Date(Temporal::Finite(i32::MIN))),
        (Type::NUMERIC, Value::Numeric("NaN ".into())),
        (Type::NUMERIC, Value::Numeric("12.3.4".into())),
        (Type::NUMERIC, Value::Numeric("1e10".into())),
        (Type::BOOL, Value::Undecodable(DecodeIssue::InvalidEncoding)),
    ] {
        let Err(err) = codec::Parameter(&value).to_sql_checked(&ty, &mut BytesMut::new()) else {
            panic!("invalid bind accepted")
        };
        assert_eq!(err.downcast_ref(), Some(&ExecutionError::InvalidParameters));
    }
}

#[test]
fn malformed_binary_arrays_and_fields_fail_without_unbounded_reservation() {
    for (ty, bytes) in [
        (Type::BOOL, &[2][..]),
        (Type::INT8, &[0; 9]),
        (Type::UUID, &[0; 15]),
        (Type::JSONB, &[2, 123, 125]),
        (Type::DATE, &i32::MAX.wrapping_sub(1).to_be_bytes()),
    ] {
        assert!(codec::decode(&ty, bytes, &mut 1024).is_err());
    }
    assert_eq!(
        codec::decode(&Type::INET, &[0], &mut 10),
        Err(codec::Fault::Invalid(DecodeIssue::UnsupportedType))
    );
    let mut bytes = encoded(&matrix(), &Type::INT4_ARRAY);
    let parse = |bytes: &[u8]| codec::decode(&Type::INT4_ARRAY, bytes, &mut 4096);
    for end in 0..bytes.len() {
        assert!(parse(&bytes[..end]).is_err());
    }
    for (offset, n) in [
        (0, 7i32),
        (4, 0),
        (4, 2),
        (8, 20),
        (12, i32::MAX),
        (16, i32::MAX),
        (28, -2),
        (28, i32::MAX),
    ] {
        let mut bad = bytes.clone();
        bad[offset..offset + 4].copy_from_slice(&n.to_be_bytes());
        assert!(parse(&bad).is_err());
    }
    assert_eq!(
        codec::decode(&Type::INT4_ARRAY, &bytes, &mut 1),
        Err(codec::Fault::Limit)
    );
    bytes.push(1);
    assert!(parse(&bytes).is_err());
    for dimensions in [
        vec![
            ArrayDimension {
                length: 1,
                lower_bound: 0
            };
            7
        ],
        vec![ArrayDimension {
            length: 1,
            lower_bound: i32::MAX,
        }],
    ] {
        assert!(ArrayValue::new(dimensions, vec![Value::Null]).is_err());
    }
}

#[test]
fn invalid_extended_text_is_bounded_exact_and_never_rebound() {
    use tokio_postgres::types::Type;
    for (ty, raw, format) in [
        (Type::TEXT, &[0xff][..], TextFormat::Text),
        (Type::JSON, &[0xff][..], TextFormat::Json),
        (Type::JSONB, &[1, 0xff][..], TextFormat::Jsonb),
    ] {
        let mut budget = raw.len();
        let value = codec::decode(&ty, raw, &mut budget).unwrap();
        assert_eq!(budget, 0);
        assert_eq!(
            value,
            Value::UnverifiedText {
                format,
                bytes: vec![0xff]
            }
        );
        assert_eq!(
            codec::decode(&ty, raw, &mut (raw.len() - 1)),
            Err(codec::Fault::Limit)
        );
        assert_eq!(
            codec::validate_parameters(&[value]),
            Err(ExecutionError::InvalidParameters)
        );
    }
    let mut bytes = Vec::new();
    for n in [1i32, 0, 25, 1, -2, 1] {
        bytes.extend(n.to_be_bytes());
    }
    bytes.push(0xff);
    let Value::Array(array) = codec::decode(&Type::TEXT_ARRAY, &bytes, &mut 1024).unwrap() else {
        panic!()
    };
    assert_eq!(array.dimensions()[0].lower_bound, -2);
    assert_eq!(
        array.elements()[0],
        Value::UnverifiedText {
            format: TextFormat::Text,
            bytes: vec![255]
        }
    );
}

#[test]
fn bind_budget_checks_count_and_aggregate_storage_before_driver_copy() {
    let mut values: Vec<_> = (0..u16::MAX).map(|_| Value::Null).collect();
    assert!(codec::validate_parameters(&values).is_ok());
    values.push(Value::Null);
    assert_eq!(
        codec::validate_parameters(&values),
        Err(ExecutionError::InvalidParameters)
    );
    let mut values = vec![Value::Bytea(vec![0; MAX_BYTES - 70])];
    assert!(codec::validate_parameters(&values).is_ok());
    values.push(Value::Null);
    assert_eq!(
        codec::validate_parameters(&values),
        Err(ExecutionError::InvalidParameters)
    );
}

#[test]
fn extreme_instants_must_allow_the_entire_confirmation_window() {
    let start = tokio::time::Instant::now();
    let (mut lo, mut hi) = (0, u64::MAX);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if start.checked_add(Duration::from_secs(mid)).is_some() {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    assert!(start.checked_add(Duration::from_secs(lo)).is_some());
    assert!(control::deadline(start, Duration::from_secs(lo)).is_none());
    assert!(control::deadline(start, Duration::from_secs(lo - 3)).is_some());
    assert!(Control::new(Duration::MAX).is_err());
}
