"""Generate disposable local credentials. Refuse to overwrite an existing setup."""
import hashlib
import json
import os
from pathlib import Path
import secrets
import uuid

os.umask(0o077)
root = Path(".local")
root.mkdir(mode=0o700)
tenant = str(uuid.uuid4())
token = secrets.token_hex(32)
ring = {
    "active": 1,
    "signing": [{"id": 1, "key_hex": secrets.token_hex(32)}],
    "producers": [
        {"tenant": tenant, "token_sha256": hashlib.sha256(token.encode()).hexdigest()}
    ],
}
(root / "keys.json").write_text(json.dumps(ring))
(root / "tenant").write_text(tenant)
(root / "auth").write_text(f"Authorization: Bearer {token}\n")
(root / "compose.env").write_text(
    f"POSTGRES_PASSWORD={secrets.token_hex(32)}\n"
    f"AUDIT_PASSWORD={secrets.token_hex(32)}\n"
    f"LOCAL_UID={os.getuid()}\nLOCAL_GID={os.getgid()}\n"
)
