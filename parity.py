"""Exercise an installed bundle using Wormation's disposable TLS fixture worker."""

import argparse
import base64
import hashlib
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

READ = "https://read.example.org"
WRITE = "https://write.example.org"
TOKENS = {READ: "fixture-reader-canary", WRITE: "fixture-writer-canary"}
ACCOUNT = json.loads(Path("fixtures/account.json").read_text())
POST = dict(json.loads(Path("fixtures/status.json").read_text()), account=ACCOUNT)
REPLY = dict(POST, id="112233445566778900", in_reply_to_id=POST["id"])
BOOST = dict(POST, id="112233445566778901", reblog=POST)
TEST = "/api/v1/accounts/verify_credentials"
SUBMIT = "/api/v1/statuses"
GET = SUBMIT + "/" + POST["id"]
LOOKUP = "/api/v1/accounts/lookup?acct=alice%40example.org"
PAGE = f"/api/v1/accounts/{ACCOUNT['id']}/statuses?limit=20"


def clean(data):
    for secret in [*TOKENS.values(), "fixture-private-canary"]:
        assert secret not in str(data), "Leaked fixture data"


class Fixture:
    def __init__(self):
        self.pending = []
        self.bodies = []

    def expect(self, *requests):
        assert not self.pending, "Previous requests missing"
        self.pending = list(requests)
        self.bodies.clear()

    def respond(self, method, path, headers, raw):
        route, *response = self.pending.pop(0)
        assert path == route, (path, route)
        publish = route == SUBMIT
        origin = WRITE if publish else READ
        assert headers["x-fixture-origin"] == origin
        assert headers.get_all("Authorization") == ["Bearer " + TOKENS[origin]]
        if publish:
            assert method == "POST" and headers.get_content_type() == "application/json"
            body = json.loads(raw)
            clean(body)
            self.bodies.append((body, headers.get("Idempotency-Key")))
        else:
            assert method == "GET" and not raw
        return response


def install(api, call, args):
    bundle = json.loads(args.bundle.read_bytes())
    component = base64.b64decode(bundle["component"], validate=True)
    if not args.marketplace:
        assert component == Path("plugin.wasm").read_bytes()
    digest = hashlib.sha256(component).hexdigest()
    plugin = api.install(
        call, args.bundle, "wormation/plugin-mastodon" if args.marketplace else None
    )
    assert plugin["hostsFromCredentials"] and not plugin.get("requestedHosts")
    (request,) = plugin["credentialRequests"]
    assert request["strategy"] == "Bearer" and request["testPath"] == TEST
    recipe = request["id"]
    version = plugin["version"]
    kinds = {
        key: f"tenantpkg.mastodon.mastodon.{key}@{version}:{digest}"
        for key in ("read", "publish")
    }
    assert set(kinds.values()) == set(plugin["kinds"])
    activation = {
        "package": "mastodon",
        "version": version,
        "installation": plugin["installation"],
        "approvedTypes": [recipe],
        "enabled": True,
        "acknowledgeUnsigned": True,
    }
    call("PluginService/SetPluginActivation", **activation)
    import forms

    token = call(
        "AuthService/IssueApiToken",
        name="Discovery",
        scopes=["flows:read", "credentials:read"],
    )["token"]
    listed = {n["type"]: n for n in call("FlowService/ListNodeTypes")["types"]}
    for kind in kinds.values():
        schema = json.loads(listed[kind]["configSchemaJson"])
        assert forms.describe(call, token, kind)["configSchema"] == schema
        assert (
            schema["pluginCredential"]["types"] == [recipe]
            and schema["pluginCredential"]["required"]
        )
    print("Editor and MCP descriptors verified", digest)
    return kinds, recipe, activation


def credential(call, recipe, url):
    result = call(
        "CredentialService/CreateCredential",
        name=url,
        type=recipe,
        fields={"origin": url, "token": TOKENS.get(url, TOKENS[READ])},
    )["credential"]
    clean(result)
    return result["id"]


def smoke(kind, recipe):
    steps = [
        ("start", "trigger.start", {}),
        (
            "lookup",
            kind,
            {
                "operation": "lookupAccount",
                "account": "alice@example.org",
                "credential": "rustmation:credential:0",
            },
        ),
        (
            "page",
            kind,
            {
                "operation": "listStatuses",
                "accountId": "{{ $json.id }}",
                "credential": "rustmation:credential:0",
            },
        ),
    ]
    return {
        "format": 1,
        "variables": {},
        "flows": [
            {
                "key": "403d105e-011a-4054-a68c-a205338c6529",
                "name": "Mastodon · Read account statuses",
                "credentials": [{"type": recipe, "name": "Mastodon read account"}],
                "settings": {"tags": ["node-smoke-test"]},
                "definition": {
                    "nodes": [
                        {
                            "id": node,
                            "type": kind,
                            "position": {"x": i * 260, "y": 0},
                            "config": config,
                        }
                        for i, (node, kind, config) in enumerate(steps)
                    ],
                    "edges": [
                        {"from": "start", "to": "lookup"},
                        {"from": "lookup", "to": "page"},
                    ],
                },
            }
        ],
    }


def execute(call, flow, last):
    saved = call(
        "FlowService/SaveFlow", flow=flow, expectedDraftVersion=flow["draftVersion"]
    )["flow"]
    reopened = call("FlowService/GetFlow", id=flow["id"])["flow"]
    assert saved["nodes"] == reopened["nodes"]
    clean(reopened)
    clean(call("VersionService/ExportBundle", flowIds=[flow["id"]]))
    run = call(
        "RunService/StartRun", flowId=flow["id"], draft=reopened, inputJson="[{}]"
    )["runId"]
    call("RunService/WatchRun", runId=run)
    state = call("RunService/GetRun", runId=run)["state"]
    clean(state)
    clean(call("RunService/ListRunTrace", runId=run))
    assert state["run"]["status"] == "succeeded", state["run"].get("error")
    result = call(
        "RunService/GetNodeData", runId=run, nodeId=last, side="DATA_SIDE_OUTPUT"
    )
    clean(result)
    return json.loads(result["itemsJson"])


def workflows(call, args, mock, kinds, recipe, reader, writer):
    draft = smoke(kinds["read"], recipe)
    if not args.export_smoke:
        assert json.loads(Path("smoke.json").read_text()) == draft, (
            "Regenerate smoke.json for this build"
        )
    (flow_id,) = call("VersionService/ImportBundle", bundleJson=json.dumps(draft))[
        "flowIds"
    ]
    read = call("FlowService/GetFlow", id=flow_id)["flow"]
    for node in read["nodes"]:
        if node["type"] == kinds["read"]:
            node["configJson"] = json.dumps(
                dict(json.loads(node["configJson"]), credential=reader)
            )
    mock.expect((LOOKUP, 200, ACCOUNT), (PAGE, 200, [BOOST, REPLY, REPLY]))
    assert execute(call, read, "page") == [BOOST, REPLY, REPLY]
    mock.expect()
    if args.export_smoke:
        Path("smoke.json").write_text(
            json.dumps(draft, indent=2, ensure_ascii=False) + "\n"
        )
    flow = call("FlowService/CreateFlow", name="Mastodon publish fixture")["flow"]
    previous = flow["nodes"][0]["id"]
    for i, op in enumerate(("createStatus", "reply"), 1):
        cfg = {
            "credential": writer,
            "operation": op,
            "visibility": "private",
            "text": f"Test 🌍 {i}",
            "idempotencyKey": f"post-{i}",
        }
        if i == 2:
            cfg.update(parentId="{{ $json.id }}", warning="Spoiler")
        flow["nodes"].append(
            {
                "id": op,
                "type": kinds["publish"],
                "configJson": json.dumps(cfg),
                "x": i * 260,
                "y": 0,
            }
        )
        flow.setdefault("edges", []).append({"from": previous, "to": op})
        previous = op
    mock.expect((SUBMIT, 200, POST), (SUBMIT, 200, REPLY))
    assert execute(call, flow, "reply") == [REPLY]
    assert mock.bodies == [
        ({"status": "Test 🌍 1", "visibility": "private"}, "post-1"),
        (
            {
                "status": "Test 🌍 2",
                "visibility": "private",
                "in_reply_to_id": POST["id"],
                "spoiler_text": "Spoiler",
            },
            "post-2",
        ),
    ]
    print("Read-only import, save/reopen, lookup → page and create → reply passed")
    if args.editor:
        import cutover

        with tempfile.TemporaryDirectory() as cache:
            subprocess.run(
                ["node", "--input-type=module"],
                cwd=args.wormation / "admin-ui",
                input=Path("editor.mjs").read_text(),
                check=True,
                text=True,
                timeout=140,
                env=dict(
                    os.environ,
                    WORMATION_API=call.url,
                    VITE_FIXTURE_CACHE=cache,
                    READ_FLOW=flow_id,
                    WRITE_FLOW=flow["id"],
                    TEST_EMAIL=cutover.EMAIL,
                    TEST_PASSWORD=cutover.PASSWORD,
                ),
            )


def denied(action):
    try:
        result = action()
    except RuntimeError as err:
        clean(err)
        return
    clean(result)
    assert result.get("status") == "failed"


def boundaries(api, call, mock, kinds, recipe, activation, reader, writer):
    cfg = {"credential": reader, "operation": "getStatus", "statusId": POST["id"]}
    mock.expect((GET, 200, POST))
    result = api.run(call, kinds["read"], cfg, [{}])
    assert json.loads(result["itemsJson"]) == [POST]
    mock.expect((PAGE + "&max_id=" + POST["id"], 200, []))
    empty = api.run(
        call,
        kinds["read"],
        {
            "credential": reader,
            "operation": "listStatuses",
            "accountId": ACCOUNT["id"],
            "maxId": POST["id"],
        },
        [{}],
    )
    assert empty["status"] == "succeeded" and json.loads(empty["itemsJson"]) == []
    mock.expect((GET, 307, {}, {"Location": WRITE + GET}))
    denied(lambda: api.run(call, kinds["read"], cfg, [{}]))
    mock.expect()
    denied(
        lambda: api.run(
            call,
            kinds["read"],
            dict(cfg, credential=credential(call, recipe, "https://192.168.10.20")),
            [{}],
        )
    )
    write = {"credential": writer, "text": "{{ $json.text }}", "visibility": "private"}
    items = [{"text": f"test {i}"} for i in range(16)]
    kind = kinds["publish"]
    denied(
        lambda: api.run(call, kind, {"visibility": "private", "text": "No send"}, [{}])
    )

    def revoke():
        call("PluginService/SetPluginActivation", **dict(activation, approvedTypes=[]))

    denied(lambda: api.resume_snapshot(call, kind, write, items, before_resume=revoke))
    call("PluginService/SetPluginActivation", **activation)
    for code in (None, 200, 401, 403, 422, 429, 503):
        mock.expect((SUBMIT, code, {"error": "fixture-private-canary"}))
        result = api.run(call, kind, write, items)
        clean(result)
        assert len(mock.bodies) == 1 and result["status"] == "failed"
        if code in (None, 200, 503):
            assert "may exist" in result["error"]
        else:
            assert str(code) in result["error"]
    mock.expect(
        *[(SUBMIT, 422, {}) if i in (0, 15) else (SUBMIT, 200, POST) for i in range(16)]
    )
    result = api.run(call, kind, write, items, collect=True)
    clean(result)
    assert [f["item"] for f in result["failures"]] == [items[0], items[15]]
    assert json.loads(result["itemsJson"]) == [POST] * 14
    assert [b["status"] for b, _ in mock.bodies] == [x["text"] for x in items]
    mock.expect()
    other = call("TeamService/CreateTenant", name="Other", slug="other")["tenantId"]
    call("TeamService/SwitchTenant", tenantId=other)
    denied(lambda: api.run(call, kind, write, items))
    print(
        "Origins, grants, redirects, failures, lost reply, batch lineage and tenant isolation passed"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wormation", type=Path, default=Path("../../wormation"))
    parser.add_argument(
        "--bundle", type=Path, default=Path("mastodon-0.1.0.wormation-plugin")
    )
    parser.add_argument("--export-smoke", action="store_true")
    parser.add_argument("--marketplace", action="store_true")
    parser.add_argument("--editor", action="store_true")
    args = parser.parse_args()
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(args.wormation.resolve() / "crates/plugin-host/fixtures"))
    import integration as api

    if "WORMATION_SERVER" in os.environ:
        api.SERVER = Path(os.environ["WORMATION_SERVER"]).resolve(strict=True)
    mock = Fixture()
    with tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryFile() as logs:
        cert, key = Path(tmp) / "cert.pem", Path(tmp) / "key.pem"
        subprocess.run(
            [
                "openssl",
                "req",
                "-x509",
                "-nodes",
                "-newkey",
                "rsa:2048",
                "-days",
                "1",
                "-subj",
                "/CN=fixture",
                "-addext",
                "subjectAltName=IP:127.0.0.1",
                "-addext",
                "basicConstraints=CA:FALSE",
                "-out",
                cert,
                "-keyout",
                key,
            ],
            check=True,
            capture_output=True,
        )
        with api.tenant(mock.respond, tls=(cert, key), log=logs, trace=True) as call:
            kinds, recipe, activation = install(api, call, args)
            reader = credential(call, recipe, READ)
            writer = credential(call, recipe, WRITE)
            mock.expect(
                (TEST, 200, dict(ACCOUNT, source={"note": "fixture-private-canary"}))
            )
            job = call("CredentialService/TestCredential", id=reader)
            events = call("CredentialService/WatchCredentialJob", jobId=job["jobId"])
            clean(events)
            assert events[-1]["job"]["status"] == "succeeded"
            workflows(call, args, mock, kinds, recipe, reader, writer)
            boundaries(api, call, mock, kinds, recipe, activation, reader, writer)
        logs.seek(0)
        clean(logs.read())
    print("Log redaction passed")


if __name__ == "__main__":
    main()
