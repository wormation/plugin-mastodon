use serde_json::Value;
use std::cell::Cell;
use wormation_plugin_sdk::guest_v3::{self as api, *};

mod forms;
mod mastodon;
#[cfg(test)]
mod tests;

const READ: &str = "mastodon.read";
const PUBLISH: &str = "mastodon.publish";
const OUTPUT_LIMIT: usize = 16 * 1024 * 1024;

// Each worker invocation has a fresh component shared across all its windows.
thread_local! {
    static REMAINING: Cell<usize> = const { Cell::new(OUTPUT_LIMIT) };
}

fn execute(
    kind: &str,
    ctx: Context,
    render: impl Fn(&str, &Source) -> Result<Value, String>,
    mut fetch: impl FnMut(&host::HttpRequest) -> Result<host::HttpResponse, String>,
) -> Result<NodeResult, NodeError> {
    let config: Value = serde_json::from_str(&ctx.config)
        .map_err(|_| NodeError::Config("Invalid Mastodon settings".into()))?;
    let action = mastodon::Action::new(kind, &config).map_err(NodeError::Config)?;
    let invalid = || NodeError::Config("Expected a main batch of up to 1024 items".into());
    let batch = ctx.batch.ok_or_else(invalid)?;
    let count = match ctx.inputs.as_slice() {
        [] => 0,
        [input] if input.port == "main" => {
            serde_json::from_str::<Vec<&serde_json::value::RawValue>>(&input.items)
                .map_err(|_| invalid())?
                .len() as u32
        }
        _ => return Err(invalid()),
    };
    if ctx.resumed
        || batch.total > 1024
        || batch.offset > batch.total
        || count != (batch.total - batch.offset).min(15)
    {
        return Err(invalid());
    }
    if batch.offset == 0 {
        REMAINING.set(OUTPUT_LIMIT);
    }
    let overflow = || {
        NodeError::Execution(
            if kind == PUBLISH {
                "Mastodon output exceeds 16 MiB. Check for published posts before rerunning."
            } else {
                "Mastodon output exceeds 16 MiB. Reduce the limit or input count."
            }
            .into(),
        )
    };
    let mut output = Vec::new();
    for index in batch.offset..batch.offset + count {
        if REMAINING.get() == 0 {
            return Err(overflow());
        }
        let origin = Source {
            port: "main".into(),
            index,
        };
        let field = |key: &str| render(key, &origin).map_err(|_| format!("Could not render {key}"));
        match action.run(field, &mut fetch) {
            Ok(items) => {
                for item in items {
                    REMAINING.set(
                        REMAINING
                            .get()
                            .checked_sub(item.len())
                            .ok_or_else(overflow)?,
                    );
                    output.push(Outcome::Item(OutputItem {
                        port: "main".into(),
                        item,
                        origin: Some(origin.clone()),
                    }));
                }
            }
            Err(error) => {
                let message = format!("Mastodon {}: {error}", action.operation);
                REMAINING.set(
                    REMAINING
                        .get()
                        .checked_sub(message.len())
                        .ok_or_else(overflow)?,
                );
                output.push(Outcome::Failure(ItemError { origin, message }));
                if !ctx.collect_item_errors {
                    break;
                }
            }
        }
    }
    Ok(NodeResult::Output(output))
}

struct Mastodon;
impl api::exports::wormation::node::node::Guest for Mastodon {
    fn descriptors() -> Vec<Descriptor> {
        forms::descriptors()
    }
    fn output_ports(_: String, _: String) -> Vec<String> {
        vec!["main".into()]
    }
    fn execute(kind: String, ctx: Context) -> Result<NodeResult, NodeError> {
        execute(
            &kind,
            ctx,
            |field, source| {
                serde_json::from_str(&host::render(field, source)?)
                    .map_err(|_| "Invalid value".into())
            },
            host::http_fetch,
        )
    }
}
api::export_v3!(Mastodon with_types_in api);

// Carry attribution even when an operator downloads only the component.
#[cfg(target_arch = "wasm32")]
#[used]
#[unsafe(link_section = "megalodon.NOTICE")]
static NOTICE: [u8; include_bytes!("../vendor/megalodon/NOTICE").len()] =
    *include_bytes!("../vendor/megalodon/NOTICE");
#[cfg(target_arch = "wasm32")]
#[used]
#[unsafe(link_section = "megalodon.LICENSE")]
static LICENSE: [u8; include_bytes!("../vendor/megalodon/LICENSE.txt").len()] =
    *include_bytes!("../vendor/megalodon/LICENSE.txt");
