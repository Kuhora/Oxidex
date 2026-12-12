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
        query_id: QueryId(id),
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
            name: marker.into(),
            schema: marker.into(),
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
            columns: ResultColumns::Script(vec![ColumnName(marker.into())]),
        },
        ExecutionEventKind::CommandComplete {
            command: CommandIndex(0),
            completion: CommandCompletion {
                driver_count: Some(0),
            },
        },
        ExecutionEventKind::Described {
            command: CommandIndex(1),
            columns: ResultColumns::Script(vec![ColumnName(marker.into())]),
        },
        ExecutionEventKind::Truncated {
            command: CommandIndex(1),
            reason: Truncation::RowBudget,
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
        ExecutionEventKind::CancelRequested,
        ExecutionEventKind::Terminal(ExecutionOutcome::Unknown(
            UnknownReason::CancellationUnconfirmed,
        )),
    ];
    for kind in kinds {
        let event = ExecutionEvent {
            query_id: request.query_id,
            kind,
        };
        assert!(!format!("{event:#?}").contains(marker));
    }
    assert_ne!(
        ExecutionOutcome::Cancelled,
        ExecutionOutcome::Unknown(UnknownReason::CancellationUnconfirmed)
    );
    let error = ExecutionError::ServerRejected;
    assert!(std::error::Error::source(&error).is_none());
    assert!(!format!("{error} {error:?} {:?}", Temporal::Finite(marker)).contains(marker));
}
