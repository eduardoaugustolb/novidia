use novidia_backend_rust::model_metadata::*;
use novidia_backend_rust::proxy::config::*;
use novidia_backend_rust::proxy::keys::*;
use std::collections::{BTreeMap, HashMap};

#[test]
fn parseia_keys_file_como_o_ts() {
    let text = "A=1\n# comment\nexport B=\"two words\"\nC='three'\n__proto__=x\nD = spaced # trailing\nEMPTY=\nNOEQUALS\nE=a#b\nconstructor=no\nprototype=no";
    let got = parse_keys_file(text);
    let expected: BTreeMap<String, String> = [
        ("A", "1"), ("B", "two words"), ("C", "three"), ("D", "spaced"), ("EMPTY", ""), ("E", "a#b"),
    ]
    .iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    assert_eq!(got, expected);
}

#[test]
fn parse_metadata_html_e_rsc() {
    let m = parse_model_metadata(r#"<html>{"specifications":{"contextLength":128000,"parameters":"70B","inputModalities":["text","image"],"outputModalities":["text"]}}</html>"#);
    assert_eq!(m.context_length, Some(128000));
    assert_eq!(m.parameters.as_deref(), Some("70B"));
    assert_eq!(m.input_modalities, Some(vec!["text".into(), "image".into()]));
    assert_eq!(m.supports_vision, Some(true));

    let m2 = parse_model_metadata("no specs here");
    assert_eq!(m2, ModelMetadata::default());

    let m3 = parse_model_metadata(r#"<html>{\"specifications\":{\"contextLength\":64000,\"inputModalities\":[\"text\"]}}</html>"#);
    assert_eq!(m3.context_length, Some(64000));
    assert_eq!(m3.supports_vision, Some(false));
}

#[test]
fn config_integer_e_limites() {
    assert_eq!(integer(Some("42"), 7), 42);
    assert_eq!(integer(Some("0"), 7), 7);
    assert_eq!(integer(Some("-3"), 7), 7);
    assert_eq!(integer(Some("x"), 7), 7);
    assert_eq!(integer(None, 7), 7);
    assert_eq!(integer(Some("3.5"), 7), 7);
    assert_eq!(GLM_DEFAULT_MIN_OUTPUT_TOKENS, 16_384);
    assert_eq!(default_transport_order(), TransportOrder::Playground);
    let mut env: HashMap<String, String> = HashMap::new();
    env.insert("PLAYGROUND_STALL_TIMEOUT".into(), "123".into());
    assert_eq!(read_setting(&env, LiveSetting::StallTimeout).as_deref(), Some("123"));
    assert_eq!(LiveSetting::StallTimeout.default_value(), 300_000);
    assert_eq!(LiveSetting::FlightReuse.min_value(), 0);
    assert_eq!(LiveSetting::WarmPool.max_value(), Some(16));
}
