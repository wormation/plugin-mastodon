use super::*;
use host::{HttpRequest, HttpResponse};
use serde_json::json;

const BASE: &str = "https://social.example.org:8443";
const LARGE: &str = "9007199254740993";

fn account() -> Value {
    serde_json::from_str(include_str!("../fixtures/account.json")).unwrap()
}

fn status() -> Value {
    let mut row: Value = serde_json::from_str(include_str!("../fixtures/status.json")).unwrap();
    row["account"] = account();
    row
}

fn response(code: u16, row: Value) -> HttpResponse {
    HttpResponse {
        status: code,
        headers: vec![],
        body: row.to_string().into_bytes(),
    }
}

fn config(op: &str) -> Value {
    json!({"operation":op,"credential":{"origin":BASE},"account":"alice@example.org",
        "accountId":LARGE,"statusId":LARGE,"maxId":"","limit":20,
        "parentId":LARGE, "text":" @alice\nHi 👋 ", "warning":"","visibility":"private","idempotencyKey":""})
}

fn call(
    kind: &str,
    data: Value,
    mut fetch: impl FnMut(&HttpRequest) -> Result<HttpResponse, String>,
) -> Result<Vec<String>, String> {
    mastodon::Action::new(kind, &data)?.run(|key| Ok(data[key].clone()), &mut fetch)
}

#[test]
fn metadata_matches_sdk_and_execution_policy() {
    let m: Value = toml::from_str(include_str!("../manifest.toml")).unwrap();
    let spec = &m["credential_types"][0];
    let expected = wormation_plugin_sdk::forms::connection(&json!({
        "kind":"bearer", "id":"account","kinds":[READ,PUBLISH],"expose":true,
        "label":"Mastodon account","test_path":"/api/v1/accounts/verify_credentials",
        "service_url":spec["service_url"],
        "fields":{"token":{"label":"User access token","description":spec["fields"][0]["description"]}}
    })).unwrap();
    for key in ["credential_types", "credential_bindings"] {
        assert_eq!(expected[key], m[key]);
    }
    assert_eq!(m["hosts_from_credentials"], true);
    for node in forms::descriptors() {
        assert_eq!(node.automatic_retry, node.kind == READ);
        assert_eq!(
            m["execution"][&node.kind]["automatic_retry"],
            node.automatic_retry
        );
        let schema: Value = serde_json::from_str(&node.config_schema).unwrap();
        assert_eq!(schema["fields"][0]["runtimeExpression"], false);
        assert!(
            schema["fields"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["name"] != "credential")
        );
    }
}

#[test]
fn lookup_and_get_use_the_selected_origin() {
    for (op, route, row) in [
        (
            "lookupAccount",
            "accounts/lookup?acct=alice%40example.org",
            account(),
        ),
        ("getStatus", "statuses/9007199254740993", status()),
    ] {
        let mut data = config(op);
        data["parentId"] = json!("invalid hidden field");
        let items = call(READ, data, |r| {
            assert_eq!(r.method, "GET");
            assert_eq!(r.url, format!("{BASE}/api/v1/{route}"));
            assert!(r.headers.is_empty() && r.body.is_none());
            Ok(response(200, row.clone()))
        })
        .unwrap();
        assert_eq!(items, [row.to_string()]);
    }
}

#[test]
fn one_page_preserves_boosts_duplicates_and_replies() {
    let mut data = config("listStatuses");
    data["maxId"] = json!(LARGE);
    let mut boost = status();
    boost["reblog"] = status();
    let mut reply = status();
    reply["in_reply_to_id"] = json!(LARGE);
    let items = call(READ, data, |r| {
        assert_eq!(
            r.url,
            format!("{BASE}/api/v1/accounts/{LARGE}/statuses?limit=20&max_id={LARGE}")
        );
        Ok(response(200, json!([boost, reply, reply])))
    })
    .unwrap();
    assert_eq!(
        items,
        [boost.to_string(), reply.to_string(), reply.to_string()]
    );
    assert!(
        call(READ, config("listStatuses"), |r| {
            assert!(r.url.ends_with("?limit=20"));
            Ok(response(200, json!([])))
        })
        .unwrap()
        .is_empty()
    );
    for invalid in [
        json!([status(), {}]),
        json!([null]),
        status(),
        json!(vec![status(); 41]),
    ] {
        assert!(
            call(READ, config("listStatuses"), |_| Ok(response(
                200,
                invalid.clone()
            )))
            .is_err()
        );
    }
}

#[test]
fn publish_maps_only_active_fields() {
    for visibility in ["private", "public", "unlisted"] {
        for op in ["createStatus", "reply"] {
            let mut data = config(op);
            data["visibility"] = json!(visibility);
            data["idempotencyKey"] = json!("post-91");
            let mut body = json!({"status":data["text"],"visibility":visibility});
            if op == "reply" {
                data["warning"] = json!("Spoiler");
                body["spoiler_text"] = json!("Spoiler");
                body["in_reply_to_id"] = json!(LARGE);
            } else {
                data["parentId"] = json!("bad hidden");
            }
            let rows = call(PUBLISH, data, |r| {
                assert_eq!(r.method, "POST");
                assert_eq!(r.url, format!("{BASE}/api/v1/statuses"));
                assert_eq!(
                    r.headers,
                    vec![
                        ("Content-Type".into(), "application/json".into()),
                        ("Idempotency-Key".into(), "post-91".into())
                    ]
                );
                assert_eq!(
                    serde_json::from_slice::<Value>(r.body.as_ref().unwrap()).unwrap(),
                    body
                );
                Ok(response(200, status()))
            })
            .unwrap();
            assert_eq!(rows, [status().to_string()]);
        }
    }
}

#[test]
fn invalid_input_never_dispatches() {
    for (kind, op, key, bad) in [
        (READ, "lookupAccount", "account", json!("a@evil.org?x=y")),
        (READ, "lookupAccount", "account", json!("@alice")),
        (READ, "getStatus", "statusId", json!("../1")),
        (READ, "listStatuses", "accountId", json!(123)),
        (READ, "listStatuses", "maxId", json!("1&limit=2")),
        (READ, "listStatuses", "limit", json!(0)),
        (READ, "listStatuses", "limit", json!(41)),
        (READ, "listStatuses", "limit", json!(1.5)),
        (READ, "reply", "parentId", json!("1")),
        (PUBLISH, "reply", "parentId", json!("")),
        (PUBLISH, "reply", "visibility", Value::Null),
        (PUBLISH, "reply", "visibility", json!("direct")),
        (PUBLISH, "createStatus", "text", json!("\t ")),
        (
            PUBLISH,
            "createStatus",
            "text",
            json!("x".repeat(2 * 1024 * 1024)),
        ),
        (
            PUBLISH,
            "createStatus",
            "credential",
            json!({"origin":"https://bad.org/path"}),
        ),
        (PUBLISH, "createStatus", "idempotencyKey", json!("\n")),
        (
            PUBLISH,
            "createStatus",
            "idempotencyKey",
            json!("x".repeat(129)),
        ),
    ] {
        let mut data = config(op);
        data[key] = bad;
        assert!(call(kind, data, |_| panic!("{key} sent")).is_err());
    }
}

fn window(offset: u32, total: u32, collect: bool) -> Context {
    Context {
        run_id: "run".into(),
        node_id: "step".into(),
        config: config("createStatus").to_string(),
        inputs: vec![PortItems {
            port: "main".into(),
            items: json!(vec![json!({}); (total - offset).min(15) as usize]).to_string(),
        }],
        batch: Some(BatchWindow { offset, total }),
        resumed: false,
        collect_item_errors: collect,
    }
}

fn render(key: &str, _: &Source) -> Result<Value, String> {
    Ok(config("createStatus")[key].clone())
}

#[test]
fn window_order_stop_and_collect() {
    execute(PUBLISH, window(0, 0, false), render, |_| panic!()).unwrap();
    assert!(execute(PUBLISH, window(0, 1025, false), render, |_| panic!()).is_err());
    for collect in [false, true] {
        let mut calls = 0;
        for offset in [0, 15] {
            let NodeResult::Output(items) =
                execute(PUBLISH, window(offset, 16, collect), render, |_| {
                    calls += 1;
                    if calls == 2 {
                        Err("secret".into())
                    } else {
                        Ok(response(200, status()))
                    }
                })
                .unwrap()
            else {
                panic!()
            };
            for (i, item) in items.iter().enumerate() {
                let index = offset + i as u32;
                match item {
                    Outcome::Item(row) => assert_eq!(row.origin.as_ref().unwrap().index, index),
                    Outcome::Failure(error) => {
                        assert_eq!(error.origin.index, 1);
                        assert!(
                            error.message.contains("may exist")
                                && !error.message.contains("secret")
                        );
                    }
                }
            }
            if !collect {
                break;
            }
        }
        assert_eq!(calls, if collect { 16 } else { 2 });
    }
}

#[test]
fn failures_do_not_leak_or_resubmit() {
    for code in [200, 401, 403, 404, 422, 429, 503] {
        let mut calls = 0;
        let error = call(PUBLISH, config("reply"), |_| {
            calls += 1;
            Ok(response(code, json!({"error":"secret"})))
        })
        .unwrap_err();
        assert_eq!(calls, 1);
        assert!(error.contains(&code.to_string()) && !error.contains("secret"));
        assert_eq!(error.contains("may exist"), matches!(code, 200 | 503));
    }
    assert!(
        call(PUBLISH, config("reply"), |_| Ok(response(
            200,
            json!("x".repeat(2 * 1024 * 1024))
        )))
        .unwrap_err()
        .contains("may exist")
    );
    REMAINING.set(1);
    let error = execute(PUBLISH, window(15, 16, false), render, |_| {
        Ok(response(200, status()))
    })
    .unwrap_err();
    assert!(matches!(error,NodeError::Execution(e) if e.contains("16 MiB")));
}
