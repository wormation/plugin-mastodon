"""Offline gates for the shared plugin release action."""

import subprocess
from pathlib import Path

subprocess.run(["cargo", "test", "--locked"], check=True)
component = Path("plugin.wasm").read_bytes()
for name in ("NOTICE", "LICENSE.txt"):
    assert Path("vendor/megalodon", name).read_bytes() in component
wit = subprocess.check_output(
    ["wasm-tools", "component", "wit", "plugin.wasm"], text=True
)
assert {
    line.strip()
    for line in wit.splitlines()
    if line.strip().startswith(("import ", "export "))
} == {
    "import wormation:node/types@0.3.0;",
    "import wormation:node/host@0.3.0;",
    "export wormation:node/node@0.3.0;",
}
