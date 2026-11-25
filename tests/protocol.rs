use parseforest::protocol::{Command, ProtocolServer};

#[test]
fn protocol_parse_edit_and_compare() {
    let mut server = ProtocolServer::new().unwrap();
    let parsed = server.execute(Command::parse("PARSE let x = a+b*c;").unwrap());
    assert!(parsed.ok, "{:?}", parsed.fields);
    let edited = server.execute(Command::parse("EDIT 1 8 9 alpha").unwrap());
    assert!(edited.ok, "{:?}", edited.fields);
    let compared = server.execute(Command::CompareFull);
    assert!(compared.ok);
    assert!(compared
        .fields
        .iter()
        .any(|field| field == "equivalent=true"));
}

#[test]
fn protocol_rejects_unknown_command_without_quitting() {
    let mut server = ProtocolServer::new().unwrap();
    assert!(Command::parse("BOGUS").is_err());
    let response = server.execute(Command::Stats);
    assert!(response.ok);
    assert!(!server.is_quitting());
}

#[test]
fn protocol_escape_round_trip() {
    use parseforest::protocol::{escape_field, unescape_field};
    let original = "a\tb\nc\\d变量";
    let encoded = escape_field(original);
    assert_eq!(unescape_field(&encoded).unwrap(), original);
}
