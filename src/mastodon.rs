use crate::{PUBLISH, READ};
use megalodon::{
    Account, GetAccountStatusesInputOptions, PostStatusInputOptions, Status, StatusVisibility,
};
use serde_json::{Value, json, value::RawValue};
use wormation_plugin_sdk::guest_v3::host::{HttpRequest, HttpResponse};

const BODY_LIMIT: usize = 2 * 1024 * 1024;
const UNCERTAIN: &str = "The post may exist. Check the Mastodon account before rerunning.";

pub struct Action<'a> {
    pub operation: &'a str,
    origin: &'a str,
    visibility: Option<StatusVisibility>,
}

fn decimal(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

fn account_query(account: &str) -> Result<String, String> {
    let (name, domain) = account
        .split_once('@')
        .map_or((account, None), |(n, d)| (n, Some(d)));
    if name.is_empty()
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || domain.is_some_and(|d| {
            d.split('.').any(|part| {
                part.is_empty()
                    || part.starts_with('-')
                    || part.ends_with('-')
                    || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        })
    {
        return Err("Enter a username or username@example.org without a leading @.".into());
    }
    // The grammar above allows only unreserved characters and a single @.
    Ok(format!(
        "accounts/lookup?acct={}",
        account.replace('@', "%40")
    ))
}

impl<'a> Action<'a> {
    pub fn new(kind: &str, config: &'a Value) -> Result<Self, String> {
        let origin = config["credential"]["origin"]
            .as_str()
            .filter(|s| {
                s.strip_prefix("https://").is_some_and(|host| {
                    !host.is_empty()
                        && host
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
                })
            })
            .ok_or("Select a Mastodon account with an HTTPS instance URL.")?;
        let operation = match (kind, config.get("operation")) {
            (READ, None) => "lookupAccount",
            (PUBLISH, None) => "createStatus",
            (_, Some(v)) => v.as_str().unwrap_or_default(),
            _ => "",
        };
        let visibility = match (kind, operation) {
            (READ, "lookupAccount" | "listStatuses" | "getStatus") => None,
            (PUBLISH, "createStatus" | "reply") => Some(match config["visibility"].as_str() {
                Some("public") => StatusVisibility::Public,
                Some("unlisted") => StatusVisibility::Unlisted,
                Some("private") => StatusVisibility::Private,
                _ => return Err("Choose Public, Unlisted or Followers only explicitly.".into()),
            }),
            _ => return Err("Choose a valid fixed Mastodon operation.".into()),
        };
        if config.get("$expressions").is_some_and(|v| {
            v.get("operation").is_some() || (visibility.is_some() && v.get("visibility").is_some())
        }) {
            return Err("Operation and visibility must be fixed.".into());
        }
        Ok(Self {
            operation,
            origin,
            visibility,
        })
    }

    fn request(
        &self,
        field: impl Fn(&str) -> Result<Value, String>,
    ) -> Result<HttpRequest, String> {
        let string = |key: &str| match field(key)? {
            Value::String(s) => Ok(s),
            _ => Err(format!("Expected text for {key}.")),
        };
        let id = |key: &str| {
            let value = string(key)?;
            decimal(&value)
                .then_some(value)
                .ok_or_else(|| format!("Use a decimal string for {key}."))
        };
        let mut req = HttpRequest {
            method: "GET".into(),
            url: format!("{}/api/v1/", self.origin),
            headers: vec![],
            body: None,
            max_response_bytes: BODY_LIMIT as u32,
            timeout_ms: 10_000,
        };
        match self.operation {
            "lookupAccount" => req.url.push_str(&account_query(&string("account")?)?),
            "getStatus" => req.url.push_str(&format!("statuses/{}", id("statusId")?)),
            "listStatuses" => {
                let limit = field("limit")?
                    .as_u64()
                    .filter(|v| (1..=40).contains(v))
                    .ok_or("Limit must be an integer from 1 to 40.")?
                    as u32;
                let cursor = string("maxId")?;
                let options = GetAccountStatusesInputOptions {
                    limit: Some(limit),
                    max_id: (!cursor.is_empty()).then_some(cursor),
                    ..Default::default()
                };
                req.url.push_str(&format!(
                    "accounts/{}/statuses?limit={}",
                    id("accountId")?,
                    options.limit.unwrap_or(20)
                ));
                if let Some(max) = options.max_id {
                    if !decimal(&max) {
                        return Err("Use a decimal string for Max ID.".into());
                    }
                    req.url.push_str(&format!("&max_id={max}"));
                }
            }
            "createStatus" | "reply" => {
                let text = string("text")?;
                if text.trim().is_empty() {
                    return Err("Enter nonblank status text.".into());
                }
                let warning = string("warning")?;
                if text.len().saturating_add(warning.len()) > BODY_LIMIT {
                    return Err("Request exceeds 2 MiB.".into());
                }
                let options = PostStatusInputOptions {
                    visibility: self.visibility.clone(),
                    in_reply_to_id: (self.operation == "reply")
                        .then(|| id("parentId"))
                        .transpose()?,
                    spoiler_text: (!warning.is_empty()).then_some(warning),
                    ..Default::default()
                };
                let mut payload = json!({"status":text,"visibility":options.visibility});
                if let Some(parent) = options.in_reply_to_id {
                    payload["in_reply_to_id"] = parent.into();
                }
                if let Some(warning) = options.spoiler_text {
                    payload["spoiler_text"] = warning.into();
                }
                let body = payload.to_string();
                if body.len() > BODY_LIMIT {
                    return Err("Request exceeds 2 MiB.".into());
                }
                req.method = "POST".into();
                req.url.push_str("statuses");
                req.body = Some(body.into_bytes());
                req.headers
                    .push(("Content-Type".into(), "application/json".into()));
                let key = string("idempotencyKey")?;
                if !key.is_empty() {
                    if key.len() > 128 || !key.bytes().all(|b| b.is_ascii_graphic()) {
                        return Err("Use 1–128 printable ASCII characters without spaces for the idempotency key.".into());
                    }
                    req.headers.push(("Idempotency-Key".into(), key));
                }
            }
            _ => unreachable!("checked operation"),
        }
        Ok(req)
    }

    pub fn run(
        &self,
        field: impl Fn(&str) -> Result<Value, String>,
        fetch: &mut impl FnMut(&HttpRequest) -> Result<HttpResponse, String>,
    ) -> Result<Vec<String>, String> {
        let request = self.request(field)?;
        let advice = if self.visibility.is_some() {
            UNCERTAIN
        } else {
            "Check the connection and response."
        };
        let res = fetch(&request).map_err(|_| format!("Request failed. {advice}"))?;
        let status = res.status;
        if !(200..300).contains(&status) {
            let message = match status {
                401 => "Check the saved user token.",
                403 => "Check token scopes and account permissions.",
                404 => "Resource unknown to this instance or inaccessible.",
                422 => "Check the fields and instance posting limits.",
                429 => "Rate limited. Wait before trying again.",
                408 | 500.. => advice,
                300..=399 => "Redirect refused. Check the instance URL.",
                _ => "Request rejected.",
            };
            return Err(format!("HTTP {status}. {message}"));
        }
        if res.body.len() > BODY_LIMIT {
            return Err(format!("Response exceeds 2 MiB. {advice}"));
        }
        self.decode(&res.body)
            .ok_or_else(|| format!("HTTP {status}. Invalid Mastodon response. {advice}"))
    }

    // Validate wire types but retain unknown fields and nested objects exactly.
    fn decode(&self, body: &[u8]) -> Option<Vec<String>> {
        let rows = if self.operation == "listStatuses" {
            let list = serde_json::from_slice::<Vec<&RawValue>>(body).ok()?;
            if list.len() > 40 {
                return None;
            }
            list
        } else {
            vec![serde_json::from_slice::<&RawValue>(body).ok()?]
        };
        rows.into_iter()
            .map(|row| {
                let id = if self.operation == "lookupAccount" {
                    serde_json::from_str::<Account>(row.get()).ok()?.id
                } else {
                    serde_json::from_str::<Status>(row.get()).ok()?.id
                };
                decimal(&id).then(|| row.get().to_owned())
            })
            .collect()
    }
}
