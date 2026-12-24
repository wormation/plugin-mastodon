use super::{PUBLISH, READ};
use serde_json::{Value, json};
use wormation_plugin_sdk::{
    forms::{Field, option, schema},
    guest_v3::{Capability, Descriptor},
};

fn node(kind: &str, name: &str, description: &str, fields: Vec<Value>) -> Descriptor {
    Descriptor {
        kind: kind.into(),
        display_name: name.into(),
        category: "Integrations".into(),
        description: description.into(),
        icon: if kind == READ { "globe" } else { "send" }.into(),
        inputs: vec!["main".into()],
        outputs: vec!["main".into()],
        dynamic_outputs: false,
        automatic_retry: kind == READ,
        requires: vec![Capability::Expressions, Capability::Batch, Capability::Http],
        config_schema: schema(json!({"fields": fields}))
            .expect("valid Mastodon fields")
            .to_string(),
    }
}

pub fn descriptors() -> Vec<Descriptor> {
    vec![
        node(READ, "Mastodon Read", "Look up an account, list a page of statuses or read a status.", vec![
            Field::operation(vec![
                option("lookupAccount","Look up account"),
                option("listStatuses","List account statuses"),
                option("getStatus","Get status"),
            ]).default_value("lookupAccount").render(),
            Field::identifier("account","Account").templates().placeholder("alice@example.org")
                .description("Local username or remote handle known to this instance. Omit the leading @.")
                .when("operation",&["lookupAccount"]).render(),
            Field::identifier("accountId","Account ID").templates().default_value("{{ $json.id }}")
                .when("operation",&["listStatuses"]).render(),
            Field::number("limit","Limit (1–40)").templates().default_value(20)
                .when("operation",&["listStatuses"]).render(),
            Field::text("maxId","Max ID").templates().default_value("")
                .description("For older posts, use the last ID of the previous page.")
                .when("operation",&["listStatuses"]).render(),
            Field::identifier("statusId","Status ID").templates().default_value("{{ $json.id }}")
                .when("operation",&["getStatus"]).render(),
        ]),
        node(PUBLISH, "Mastodon Publish", "Publish one text status or reply per input item.", vec![
            Field::operation(vec![option("createStatus","Create status"),option("reply","Reply")])
                .default_value("createStatus").render(),
            Field::identifier("parentId","Parent status ID").templates().default_value("{{ $json.id }}")
                .when("operation",&["reply"]).render(),
            Field::multiline("text","Text").templates().required(true)
                .description("Include any mentions yourself. Each input publishes a separate post.").render(),
            Field::select("visibility","Visibility",vec![
                option("private","Followers only"), option("unlisted","Unlisted"), option("public","Public"),
            ]).runtime_expression(false).required(true)
                .description("Choose an audience appropriate to the thread. Replies do not inherit visibility.").render(),
            Field::text("warning","Content warning").templates().default_value("").render(),
            Field::text("idempotencyKey","Idempotency key").templates().default_value("")
                .description("Optional unique key per logical post. Mastodon remembers it for up to one hour.").render(),
        ]),
    ]
}
