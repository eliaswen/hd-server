use std::io::Read;

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use super::*;
use crate::{
    net::{
        connection::{ConnectionActivity, Dumps, MAX_PAYLOAD, serve},
        session::{Config, tests::{TestClient, config}},
    },
    protocol::{messages::OwnHomeData, scframe::{Frame, try_parse}},
};

fn telemetry(url: &str, options: &TelemetryOptions, store: &Arc<Store>, dir: &Path) -> Arc<Telemetry> {
    Telemetry::with_url(url, options, json!({"idle_secs": 900}), store.clone(), &dir.join("telemetry-id")).unwrap().unwrap()
}

/// Answers one request per status and returns the reports it received.
async fn receiver(statuses: &'static [&'static str]) -> (String, tokio::task::JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/report", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut reports = Vec::new();
        for status in statuses {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let body = loop {
                assert!(stream.read_buf(&mut request).await.unwrap() > 0);
                let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
                assert!(head.starts_with("post /v1/report "), "{head}");
                assert!(head.contains("content-encoding: deflate"), "{head}");
                let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length: ")).unwrap().parse().unwrap();
                if request.len() >= end + 4 + len { break request[end + 4..].to_vec() }
            };
            let mut text = String::new();
            flate2::read::ZlibDecoder::new(&body[..]).read_to_string(&mut text).unwrap();
            reports.push(serde_json::from_str(&text).unwrap());
            stream.write_all(format!("HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").as_bytes())
                .await.unwrap();
        }
        reports
    });
    (url, task)
}

async fn read(stream: &mut TcpStream) -> Frame {
    let mut pending = Vec::new();
    loop {
        if let Some(frame) = try_parse(&mut pending, MAX_PAYLOAD).unwrap() { return frame }
        assert!(stream.read_buf(&mut pending).await.unwrap() > 0);
    }
}

#[test]
fn everything_is_sent_unless_turned_off() {
    let parse = |text: &str| toml::from_str::<TelemetryOptions>(text).unwrap();
    assert!(!parse("").disabled());
    assert!(parse("enabled = false").disabled());
    for unknown in ["platform", "configuration", "failed_turns", "failed_messages", "connection_dumps", "users", "user", "url", "interval_hours"] {
        assert!(toml::from_str::<TelemetryOptions>(&format!("{unknown} = false")).is_err(), "{unknown}");
    }
}

#[test]
fn telemetry_that_is_off_is_not_started_and_leaves_no_id() {
    let (store, dir) = crate::storage::test_store("telemetry-off");
    let options = TelemetryOptions { enabled: false, ..Default::default() };
    let id_file = dir.join("telemetry-id");
    assert!(Telemetry::new(&options, json!({}), store.clone(), &id_file).unwrap().is_none());
    assert!(!id_file.exists());
    assert_eq!(reqwest::Url::parse(URL).unwrap().scheme(), "https");
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_failing_connection_is_reported_without_its_token() {
    let (store, dir) = crate::storage::test_store("telemetry");
    let (url, receiver) = receiver(&["204 No Content"]).await;
    let telemetry = telemetry(&url, &TelemetryOptions::default(), &store, &dir);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut socket = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (stream, _) = listener.accept().await.unwrap();
    let cfg = Config { accounts: Some(store.clone()), account_home: true, ..config() };
    let observed = telemetry.clone();
    let server = tokio::spawn(async move {
        let connection = Arc::new(ConnectionActivity::default()).open();
        observe(Some(observed), serve(stream, Dumps::disabled(), &cfg, &connection)).await
    });

    let client = TestClient::new(&config().secret);
    socket.write_all(&TestClient::hello().to_wire()).await.unwrap();
    let hello = read(&mut socket).await;
    socket.write_all(&client.login(&hello).to_wire()).await.unwrap();
    let ok = read(&mut socket).await;
    let (account, mut ciphers) = client.login_ok(&ok);
    assert!(account.pass_token.len() > 8);
    // A type without a handler, twice, and a turn that does not parse.
    for (msg_type, body) in [(10999, &[0xab, 0xcd][..]), (10999, &[0xab, 0xcd]), (11292, &[0xff])] {
        socket.write_all(&ciphers.send(msg_type, body).to_wire()).await.unwrap();
    }
    socket.shutdown().await.unwrap();
    server.await.unwrap().unwrap();
    telemetry.finish().await;

    let report = receiver.await.unwrap().pop().unwrap();
    assert_eq!(report["schema"], 1);
    assert_eq!(report["platform"]["os"], std::env::consts::OS);
    assert_eq!(report["configuration"]["idle_secs"], 900);
    assert_eq!(report["messages"]["total"], 5);
    let unhandled = &report["messages"]["failures"][0];
    assert_eq!((&unhandled["type"], &unhandled["kind"], &unhandled["count"]), (&json!(10999), &json!("unhandled"), &json!(2)));
    assert_eq!(unhandled["samples"][0]["body"], "abcd");
    assert_eq!(report["turns"]["total"], 1);
    let turn = &report["turns"]["failures"][0];
    assert_eq!((&turn["kind"], &turn["samples"][0]["body"]), (&json!("undecodable"), &json!("ff")));

    let users = &report["users"];
    assert_eq!((&users["accounts"], &users["active"], &users["peak_connections"]), (&json!(1), &json!(1), &json!(1)));
    assert_eq!(users["active_users"][0]["sessions"], 1);
    assert_eq!(users["active_users"][0]["failures"], 3);
    assert!(users["active_users"][0]["level"].is_u64());

    let dump = &report["connection_dumps"]["dumps"][0];
    assert_eq!(dump["failures"].as_array().unwrap().len(), 3);
    let messages = dump["messages"].as_array().unwrap();
    let types: Vec<_> = messages.iter().map(|m| m["type"].as_u64().unwrap()).collect();
    assert_eq!(types, [10100, 20100, 10101, 29501, 10999, 10999, 11292]);
    for login in &messages[2..4] {
        assert!(login["body"].is_null() && login["len"].as_u64().unwrap() > 0, "{login}");
    }
    assert!(messages[0]["body"].is_string());
    let text = report.to_string();
    assert!(!text.contains(&account.pass_token) && !text.contains(&hex(account.pass_token.as_bytes())));
    drop(telemetry);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn reports_are_kept_while_the_server_is_down_and_dropped_when_refused() {
    let (store, dir) = crate::storage::test_store("telemetry-retry");
    let (url, receiver) = receiver(&["503 Service Unavailable", "200 OK", "400 Bad Request"]).await;
    let telemetry = telemetry(&url, &TelemetryOptions::default(), &store, &dir);
    telemetry.queue_report().await;
    telemetry.deliver().await;
    assert_eq!(telemetry.state().outbox.len(), 1);
    telemetry.deliver().await;
    assert!(telemetry.state().outbox.is_empty());
    telemetry.queue_report().await;
    telemetry.deliver().await;
    assert!(telemetry.state().outbox.is_empty());
    let reports = receiver.await.unwrap();
    assert_eq!(reports[0]["report_id"], reports[1]["report_id"]);
    assert_ne!(reports[1]["report_id"], reports[2]["report_id"]);
    assert_eq!(reports[1]["install_id"], reports[2]["install_id"]);
    assert!(reports[0].get("users").is_some());
    for _ in 0..MAX_OUTBOX + 2 { telemetry.queue_report().await }
    assert_eq!(telemetry.state().outbox.len(), MAX_OUTBOX);
    drop(telemetry);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_long_connection_keeps_its_last_farm_and_repeated_failures_few_dumps() {
    let (store, dir) = crate::storage::test_store("telemetry-limits");
    let telemetry = telemetry("http://127.0.0.1:1/r", &TelemetryOptions::default(), &store, &dir);
    for _ in 0..MAX_DUMPS_PER_FAILURE + 2 {
        observe(Some(telemetry.clone()), async {
            use crate::protocol::Message;
            sent(OwnHomeData::TYPE, &[1; 100]);
            for _ in 0..5 { sent(10998, &vec![0; 500_000]) }
            frame(10999);
            received(10999, &[2]);
            for _ in 0..MAX_SAMPLES + 5 { message_failed("unhandled", "no handler") }
        }).await;
    }
    let state = telemetry.state();
    let period = &state.period;
    assert_eq!(state.open_connections, 0);
    assert_eq!(period.dumps.len() as u32, MAX_DUMPS_PER_FAILURE);
    assert_eq!(period.omitted_dumps, 2);
    let dump = &period.dumps[0].0;
    assert_eq!(dump["dropped_messages"], 1);
    assert_eq!(dump["messages"][0]["type"], 26017);
    let failure = &period.failures[&(Subject::Message(10999), "unhandled")];
    assert_eq!(failure.samples.len(), MAX_SAMPLES);
    assert_eq!(failure.count, u64::from(MAX_DUMPS_PER_FAILURE + 2) * (MAX_SAMPLES as u64 + 5));
    drop(state);
    drop(telemetry);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}
