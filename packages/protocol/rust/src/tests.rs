use super::*;
use std::path::PathBuf;

fn fixture(name: &str) -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

#[test]
fn valid_requests_parse() {
    for req in fixture("requests.valid.json").as_array().unwrap() {
        let raw: RawRequest = serde_json::from_value(req.clone()).unwrap();
        Command::parse(&raw, false).unwrap_or_else(|e| panic!("{req}: {e:?}"));
        assert!(
            OPS.contains(&raw.op.as_str()),
            "{} missing from OPS",
            raw.op
        );
    }
}

#[test]
fn every_op_has_a_valid_fixture() {
    let ops: Vec<String> = fixture("requests.valid.json")
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["op"].as_str().unwrap().to_string())
        .collect();
    for op in OPS {
        assert!(ops.iter().any(|o| o == op), "no fixture for {op}");
    }
}

#[test]
fn invalid_requests_rejected_with_code() {
    for case in fixture("requests.invalid.json").as_array().unwrap() {
        let expected: ErrorCode = serde_json::from_value(case["code"].clone()).unwrap();
        let raw: RawRequest = serde_json::from_value(case["request"].clone()).unwrap();
        let err = Command::parse(&raw, false).expect_err(&case.to_string());
        assert_eq!(err.code, expected, "{case}");
    }
}

#[test]
fn spec_example_job_create() {
    let raw: RawRequest = serde_json::from_str(
        r#"{"v":1,"id":"r42","op":"job.create","data":{"requestKey":"6f376fc1-8501-4687-aee2-6d842a510c42","sourceId":"s7","preset":"audio-mp3","bitrateKbps":192}}"#,
    )
    .unwrap();
    match Command::parse(&raw, false).unwrap() {
        Command::JobCreate(c) => {
            assert_eq!(c.source_id, "s7");
            assert_eq!(c.bitrate_kbps, Some(192));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn attach_only_from_host() {
    let raw: RawRequest = serde_json::from_str(
        r#"{"v":1,"id":"h","op":"_attach","data":{"browser":"firefox","extensionId":"easytools@easytools.app","hostVersion":"0.1.0"}}"#,
    )
    .unwrap();
    assert!(Command::parse(&raw, false).is_err());
    assert!(matches!(Command::parse(&raw, true), Ok(Command::Attach(_))));
}

#[test]
fn messages_round_trip() {
    let m = fixture("messages.json");
    for r in m["responses"].as_array().unwrap() {
        let parsed: Response = serde_json::from_value(r.clone()).unwrap();
        assert_eq!(&serde_json::to_value(&parsed).unwrap(), r);
    }
    for e in m["events"].as_array().unwrap() {
        let parsed: Event = serde_json::from_value(e.clone()).unwrap();
        assert_eq!(&serde_json::to_value(&parsed).unwrap(), e);
    }
}

#[test]
fn frames_round_trip_and_limit() {
    let payload = br#"{"v":1}"#;
    let bytes = frame::encode(payload);
    let mut cur = std::io::Cursor::new(bytes.clone());
    assert_eq!(frame::read_frame(&mut cur, 100).unwrap(), payload);
    assert!(matches!(
        frame::read_frame(&mut cur, 100),
        Err(frame::FrameError::Eof)
    ));
    let mut cur = std::io::Cursor::new(bytes);
    assert!(matches!(
        frame::read_frame(&mut cur, 3),
        Err(frame::FrameError::TooLarge(7))
    ));
}
