use super::*;
use PublicError::*;
use oxidex_core::execution as core;
use serde_json::{Value as Json, json};

fn id(n: u64) -> NonZeroU64 {
    NonZeroU64::new(n).unwrap()
}

fn local() -> tauri::Url {
    if tauri::is_dev() {
        "http://127.0.0.1:5173/"
    } else {
        "http://tauri.localhost/"
    }
    .parse()
    .unwrap()
}

fn caller(origin: &tauri::Url) -> Caller<'_> {
    Caller {
        window: "main",
        webview: "main",
        origin,
        document: id(1),
        acl_allowed: true,
    }
}

fn session() -> Grant {
    Grant {
        owner: id(1),
        target: Target::Session {
            session: id(2),
            active_query: Some(id(3)),
        },
    }
}

fn inspect(
    caller: &Caller<'_>,
    grant: Option<&Grant>,
    body: &InvokeBody,
) -> Result<(), PublicError> {
    Ingress::default().inspect(caller, grant, body)
}

fn check(bytes: &[u8]) -> Result<(), PublicError> {
    inspect(
        &caller(&local()),
        Some(&session()),
        &InvokeBody::Raw(bytes.to_vec()),
    )
}

fn statement(parameters: Json) -> Json {
    json!({"execute":{"sessionId":"2","requestId":"18446744073709551615",
        "sql":{"statement":{"text":"SELECT $1","parameters":parameters}},
        "options":{"timeoutMs":60000,"maxRows":1000,"maxBytes":16777216,"batchRows":100}}})
}

#[test]
fn message_string_and_binary_boundaries() {
    let mut body = br#"{"close":{"sessionId":"2"}}"#.to_vec();
    body.resize(preflight::MESSAGE, b' ');
    assert_eq!(check(&body), Ok(()));
    body.push(b' ');
    assert_eq!(check(&body), Err(LimitExceeded));

    for (len, expected) in [
        (preflight::STRING, Ok(())),
        (preflight::STRING + 1, Err(LimitExceeded)),
    ] {
        for tag in ["text", "bytea"] {
            let message = statement(json!([{(tag): "a".repeat(len)}]));
            assert_eq!(check(message.to_string().as_bytes()), expected);
        }
    }
    assert_eq!(
        check(statement(json!([{"bytea":"a"}])).to_string().as_bytes()),
        Err(InvalidInput)
    );
}

#[test]
fn structural_limits_precede_schema_validation() {
    let scan = |s: String| preflight::check(s.as_bytes());
    let deep = |n| format!("{}null{}", r#"{"x":"#.repeat(n), "}".repeat(n));
    assert_eq!(scan(deep(preflight::DEPTH)), Ok(()));
    assert_eq!(scan(deep(preflight::DEPTH + 1)), Err(LimitExceeded));
    let members =
        |n| Json::Object((0..n).map(|i| (format!("k{i}"), Json::Null)).collect()).to_string();
    assert_eq!(scan(members(preflight::MEMBERS)), Ok(()));
    assert_eq!(scan(members(preflight::MEMBERS + 1)), Err(LimitExceeded));
    // Three outer slots and three per group, then one per NULL or empty object.
    let slots = |extra| {
        json!({"parameters":[{"elements":vec![Json::Null;1024]},
        {"elements":vec![json!({});1024]}, {"elements":vec![Json::Null;1024]},
        {"elements":vec![Json::Null;preflight::SLOTS-3072-15+extra]}]})
        .to_string()
    };
    assert_eq!(scan(slots(0)), Ok(()));
    assert_eq!(scan(slots(1)), Err(LimitExceeded));
    let parameter =
        |n| json!({"parameters":[{"a":"a".repeat(60000),"b":"b".repeat(n)}]}).to_string();
    let remaining = preflight::PARAMETER - r#"{"a":"","b":""}"#.len() - 60000;
    assert_eq!(scan(parameter(remaining)), Ok(()));
    assert_eq!(scan(parameter(remaining + 1)), Err(LimitExceeded));
}

#[test]
fn nulls_and_array_shape_are_bounded() {
    for (n, expected) in [(128, Ok(())), (129, Err(LimitExceeded))] {
        assert_eq!(
            check(statement(json!(vec![Json::Null; n])).to_string().as_bytes()),
            expected
        );
    }
    for (n, expected) in [(1024, Ok(())), (1025, Err(LimitExceeded))] {
        let array = json!({"array":{"dimensions":[{"lowerBound":-4,"length":n}],"elements":vec![Json::Null;n]}});
        assert_eq!(
            check(statement(json!([array])).to_string().as_bytes()),
            expected
        );
    }
    let dim = json!({"lowerBound":0,"length":2147483647});
    let overflow = json!({"array":{"dimensions":vec![dim;3],"elements":[]}});
    assert_eq!(
        check(statement(json!([overflow])).to_string().as_bytes()),
        Err(InvalidInput)
    );
}

#[test]
fn malformed_unknown_duplicate_positional_and_invalid_ids_fail_closed() {
    for bytes in [
        &b"\xff"[..],
        b"",
        b"{",
        b"null",
        b"{} {}",
        br#"{"close":["2"]}"#,
        br#"{"close":{"sessionId":"2","owner":"1"}}"#,
        br#"{"close":{"sessionId":"2","sessionId":"2"}}"#,
        br#"{"close":{"sessionId":"2"},"close":{"sessionId":"2"}}"#,
        br#"{"close":{"session\u0049d":"2"}}"#,
        br#"{"close":{"sessionId":2}}"#,
        br#"{"close":{"sessionId":"\ud800"}}"#,
        br#"{"close":{"sessionId":"2",}}"#,
    ] {
        assert_eq!(check(bytes), Err(InvalidInput));
    }
    for invalid in ["0", "02", "+2", "-1", "2 ", "18446744073709551616"] {
        assert_eq!(
            check(
                json!({"close":{"sessionId":invalid}})
                    .to_string()
                    .as_bytes()
            ),
            Err(InvalidInput)
        );
    }
}

#[test]
fn authorization_is_separate_from_input_and_requires_native_ownership() {
    let origin = local();
    let trusted = caller(&origin);
    let grant = session();
    let body = InvokeBody::Raw(br#"{"cancel":{"sessionId":"2","queryId":"3"}}"#.to_vec());
    assert_eq!(inspect(&trusted, Some(&grant), &body), Ok(()));
    let remote = "https://example.org".parse().unwrap();
    for denied in [
        Caller {
            document: id(4),
            ..trusted
        },
        Caller {
            acl_allowed: false,
            ..trusted
        },
        Caller {
            window: "other",
            ..trusted
        },
        Caller {
            webview: "other",
            ..trusted
        },
        caller(&remote),
    ] {
        assert_eq!(inspect(&denied, Some(&grant), &body), Err(Unauthorized));
    }
    assert_eq!(inspect(&trusted, None, &body), Err(Unauthorized));
    assert_eq!(
        inspect(&trusted, Some(&grant), &InvokeBody::Json(Json::Null)),
        Err(RawRequired)
    );
    assert_eq!(
        check(br#"{"cancel":{"sessionId":"2","queryId":"4"}}"#),
        Err(Unauthorized)
    );
    assert_eq!(check(br#"{"close":{"sessionId":"4"}}"#), Err(Unauthorized));
}

#[test]
fn concurrent_permits_are_bounded_and_released() {
    let ingress = Ingress::default();
    let active = &ingress.active;
    let invalid = InvokeBody::Raw(b"{".to_vec());
    let permits: Vec<_> = (0..CONCURRENT)
        .map(|_| Permit::acquire(active).unwrap())
        .collect();
    assert_eq!(
        ingress.inspect(&caller(&local()), Some(&session()), &invalid),
        Err(Busy)
    );
    drop(permits);
    assert_eq!(
        ingress.inspect(&caller(&local()), Some(&session()), &invalid),
        Err(InvalidInput)
    );
    assert_eq!(active.load(Ordering::Relaxed), 0);
    active.store(usize::MAX, Ordering::Relaxed);
    assert!(matches!(Permit::acquire(active), Err(Busy)));
}

#[test]
fn bounded_arrays_and_scripts_reject_ambiguous_shapes() {
    for (n, expected) in [(6, Ok(())), (7, Err(LimitExceeded))] {
        let dimensions = vec![json!({"lowerBound":1,"length":1}); n];
        let array = json!({"array":{"dimensions":dimensions, "elements":[null]}});
        assert_eq!(
            check(statement(json!([array])).to_string().as_bytes()),
            expected
        );
    }
    let mut request = statement(json!([]));
    request["execute"]["sql"] = json!({"script":"SELECT '😀'; SELECT 2"});
    assert_eq!(check(request.to_string().as_bytes()), Ok(()));
    request["execute"]["sql"]["parameters"] = json!([]);
    assert_eq!(check(request.to_string().as_bytes()), Err(InvalidInput));
    let nested = json!({"array":{"dimensions":[], "elements":[]}});
    let outer = json!({"array":{"dimensions":[{"lowerBound":1,"length":1}], "elements":[nested]}});
    assert_eq!(
        check(statement(json!([outer])).to_string().as_bytes()),
        Err(InvalidInput)
    );
}

#[test]
fn round_trip_exact_core_fields() {
    use core::{ArrayDimension, ArrayValue, Temporal, Value::*};
    let array = ArrayValue::new(
        vec![
            ArrayDimension {
                lower_bound: -3,
                length: 2,
            },
            ArrayDimension {
                lower_bound: 7,
                length: 2,
            },
        ],
        vec![Null, BigInt(i64::MIN), BigInt(i64::MAX), Null],
    )
    .unwrap();
    for value in [
        Array(array),
        Null,
        Bool(true),
        Int16(i16::MIN),
        Int32(i32::MAX),
        BigInt(i64::MIN),
        BigInt(i64::MAX),
        Numeric("123456789012345678901234567890.00100".into()),
        Numeric("NaN".into()),
        Numeric("-Infinity".into()),
        Numeric("Infinity".into()),
        Float32Bits(0x80000000),
        Float64Bits(0x7ff8000000000042),
        Float64Bits(u64::MAX),
        Uuid([0xab; 16]),
        Bytea(vec![0, 127, 255]),
        Text("a\u{301}😀".into()),
        Date(Temporal::NegativeInfinity),
        Date(Temporal::Finite(-123)),
        Timestamp(Temporal::PositiveInfinity),
        TimestampTz(Temporal::Finite(9223371331199999999)),
        Json(r#"{"n":99999999999999999999}"#.into()),
        Jsonb(" [ 1.2300 ] ".into()),
    ] {
        let bytes = serde_json::to_vec(&output::field(
            &value,
            core::TextInterpretation::PreserveBytes,
        ))
        .unwrap();
        let bind = input::bind(serde_json::from_slice(&bytes).unwrap()).unwrap();
        assert_eq!(bind, value);
    }
}

#[test]
fn unverified_bytes_are_lossless_and_output_only() {
    use core::{TextFormat, TextInterpretation::*, Value};
    for (raw, policy, expected) in [
        (&b"abc"[..], PreserveBytes, json!({"ascii":"abc"})),
        (
            "é".as_bytes(),
            PreserveBytes,
            json!({"uninterpreted":"c3a9"}),
        ),
        ("é".as_bytes(), AssumeUtf8, json!({"assumedUtf8":"é"})),
        (b"\xff\0", AssumeUtf8, json!({"invalidUtf8":"ff00"})),
        (b"a\0", AssumeUtf8, json!({"uninterpreted":"6100"})),
    ] {
        let value = Value::UnverifiedText {
            format: TextFormat::Jsonb,
            bytes: raw.to_vec(),
        };
        let wire = serde_json::to_value(output::field(&value, policy)).unwrap();
        assert_eq!(wire["unverifiedText"]["view"], expected);
        assert_eq!(
            check(statement(json!([wire])).to_string().as_bytes()),
            Err(InvalidInput)
        );
    }
}

#[test]
fn invalid_binds_limits_and_config_cannot_trigger_database_work() {
    for value in [
        json!({"bigInt":9007199254740992u64}),
        json!({"numeric":2}),
        json!({"numeric":"1e9"}),
        json!({"numeric":"1."}),
        json!({"text":"x\0"}),
        json!({"timestamp":"9223371331200000000"}),
        json!({"uuid":"ff"}),
        json!({"bytea":"zz"}),
        json!({"json":"{"}),
        json!({"scriptField":"secret"}),
        json!({"undecodable":"unsupportedType"}),
        json!({"float64Bits":"18446744073709551616"}),
    ] {
        assert_eq!(
            check(statement(json!([value])).to_string().as_bytes()),
            Err(InvalidInput)
        );
    }
    for (key, value) in [
        ("timeoutMs", 0),
        ("maxRows", 1001),
        ("batchRows", 101),
        ("maxBytes", 16777217),
    ] {
        let mut message = statement(json!([]));
        message["execute"]["options"][key] = json!(value);
        assert_eq!(check(message.to_string().as_bytes()), Err(InvalidInput));
    }
    let mut request = json!({"connect":{"profileId":"7","config":{"host":"localhost","port":5432,
        "database":"test","username":"test","password":"sentinel-password","tls":"verifyFull",
        "timeoutMs":10000,"frameBytes":4194304}}});
    let profile = Grant {
        owner: id(1),
        target: Target::Profile(id(7)),
    };
    let validate = |data: &Json| {
        inspect(
            &caller(&local()),
            Some(&profile),
            &InvokeBody::Raw(data.to_string().into_bytes()),
        )
    };
    assert_eq!(validate(&request), Ok(()));
    request["connect"]["config"]["host"] = json!("postgres://sentinel-password@localhost");
    let error = validate(&request).unwrap_err();
    assert_eq!(serde_json::to_string(&error).unwrap(), r#""invalidInput""#);
}

#[test]
fn cancellation_evidence_and_errors_are_independent() {
    use core::{
        CancelDelivery, CancelOrigin, ExecutionOutcome, ExecutionReport, SessionDisposition,
        Submission, TransactionState, UnknownReason,
    };
    let report = ExecutionReport {
        submission: Submission::Execute,
        cancellation: Some(CancelOrigin::Timeout),
        delivery: CancelDelivery::Sent,
        sqlstate: None,
        output_complete: false,
        previous_transaction: TransactionState::InTransaction,
        transaction: TransactionState::Unknown,
        session: SessionDisposition::Retired,
    };
    let wire = serde_json::to_value(output::Report::from(report)).unwrap();
    assert_eq!(
        wire,
        json!({"submission":"execute","cancellation":"timeout","delivery":"sent",
        "sqlstate":null,"outputComplete":false,"previousTransaction":"inTransaction","transaction":"unknown","session":"retired"})
    );
    for (outcome, expected) in [
        (ExecutionOutcome::Cancelled, json!("cancelled")),
        (
            ExecutionOutcome::TimedOutBeforeSubmission,
            json!("timedOutBeforeSubmission"),
        ),
        (
            ExecutionOutcome::Failed(core::ExecutionError::ServerRejected(None)),
            json!({"failed":"serverRejected"}),
        ),
        (
            ExecutionOutcome::Unknown(UnknownReason::CancellationUnconfirmed),
            json!({"unknown":"cancellationUnconfirmed"}),
        ),
    ] {
        assert_eq!(
            serde_json::to_value(output::Outcome::from(outcome)).unwrap(),
            expected
        );
    }
}

#[cfg(all(windows, feature = "custom-protocol"))]
mod transport;

#[cfg(all(windows, feature = "custom-protocol"))]
mod measurement;
