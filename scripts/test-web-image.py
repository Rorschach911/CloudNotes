"""Smoke-test a Docker image or local server with disposable data on loopback."""
import argparse
import json
import os
import secrets
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

parser = argparse.ArgumentParser(description=__doc__)
mode = parser.add_mutually_exclusive_group(required=True)
mode.add_argument("image", nargs="?")
mode.add_argument("--binary", type=Path, help="local cloudnotes-server executable, requires a built UI")
args = parser.parse_args()
name = "cloudnotes-check-" + secrets.token_hex(8)
password = secrets.token_hex(16) + "Aa1!"
env = {key: value for key, value in os.environ.items() if not key.startswith("CLOUDNOTES_")}
env.update(CLOUDNOTES_KEY=secrets.token_hex(32), CLOUDNOTES_PASSWORD=password)


def docker(*args):
    return subprocess.check_output(["docker", *args], env=env, text=True).strip()


@contextmanager
def server():
    if args.binary:
        with subprocess.Popen([args.binary.resolve()], env=env, stdout=subprocess.PIPE, text=True) as proc:
            try:
                message = proc.stdout.readline().strip()
                prefix = "CloudNotes listening on 127.0.0.1:"
                if not message.startswith(prefix):
                    raise RuntimeError("Local server startup failed")
                yield "http://127.0.0.1:" + str(int(message[len(prefix):]))
            finally:
                proc.terminate()
        return
    docker("run", "-d", "--name", name, "--read-only", "--cap-drop=ALL",
           "--security-opt=no-new-privileges", "--tmpfs", "/tmp:rw,nosuid,nodev,noexec,mode=1777",
           "--health-interval=2s", "-v", name + ":/data", "-p", "127.0.0.1::8080",
           "-e", "CLOUDNOTES_KEY", "-e", "CLOUDNOTES_PASSWORD", args.image)
    try:
        for _ in range(45):
            if docker("inspect", "-f", "{{.State.Health.Status}}", name) == "healthy":
                break
            time.sleep(1)
        else:
            raise RuntimeError("Container unhealthy: " + docker("logs", name))
        yield "http://" + docker("port", name, "8080/tcp")
    finally:
        docker("rm", "-f", name)


def api(path, data=None, cookie="", expected=200, csrf=True):
    headers = {"Content-Type": "application/json"}
    if cookie:
        headers["Cookie"] = cookie
    if csrf:
        headers["X-CloudNotes"] = "1"
    body = None if data is None else json.dumps(data).encode()
    try:
        endpoint = path if path.startswith("/") else "/api/" + path
        response = urlopen(Request(url + endpoint, body, headers), timeout=60)
    except HTTPError as exc:
        response = exc
    with response:
        if response.status != expected:
            raise AssertionError(f"{path} returned {response.status}, expected {expected}")
        if expected != 200:
            return
        assert response.headers["Cache-Control"] == "no-store"
        return json.load(response)


def registry_snapshot():
    if args.binary:
        data = Path(env["CLOUDNOTES_DATA_DIR"])
        assert (data / "backups-web").is_dir()
        return (data / "accounts.enc").read_bytes()
    docker("exec", name, "test", "-d", "/data/backups-web")
    return docker("exec", name, "sha256sum", "/data/accounts.enc")


if args.binary:
    temp = tempfile.TemporaryDirectory(prefix="cloudnotes-check-")
    env.update(CLOUDNOTES_DATA_DIR=temp.name, CLOUDNOTES_BIND="127.0.0.1:0",
               CLOUDNOTES_STATIC_DIR=str(Path(__file__).resolve().parents[1] / "apps/cloudnotes/dist"))
else:
    docker("volume", "create", name)
try:
    with server() as url:
        with urlopen(url + "/healthz", timeout=10) as response:
            assert response.status == 200
        if args.image:
            assert docker("inspect", "-f", "{{.Config.User}}", name) == "10001:10001"
        with urlopen(url, timeout=10) as response:
            assert b'id="root"' in response.read()
        api("session", expected=401)
        api("rpc/get_security_status", {}, expected=401)
        api("rpc/init_pin_security", {"input": {"pin": "123456"}}, expected=401)
        api("rpc/unlock_with_pin", {"pin": "123456"}, expected=401)
        api("login", {"password": password}, csrf=False, expected=403)
        api("login", {"password": 1234}, expected=422)
        api("login", {"password": password}, expected=400)
        challenge = api("captcha")
        assert set(challenge) == {"id", "image"}
        assert challenge["image"].startswith("data:image/png;base64,iVBOR")
        login = {"username": "admin", "password": password,
                 "captcha_id": challenge["id"], "answer": "not-a-number"}
        api("login", login, expected=400)
        api("login/verify", {"challenge": "invalid", "code": "000000"}, expected=400)
        recovery = api("login/recovery/start", {"username": "admin"})
        positions = recovery["positions"]
        assert set(recovery) == {"challenge", "positions"}
        assert len(positions) == 3 and positions == sorted(set(positions))
        assert all(1 <= n <= 24 for n in positions)
        api("admin/users", expected=401)
        api("admin/users/delete", {}, expected=401)
        api("admin/security", expected=401)
        api("admin/security", {}, expected=401)
        api("admin/smtp", expected=401)
        api("admin/smtp", {}, expected=401)
        api("admin/smtp/test", {}, expected=401)
        api("admin/logs", expected=401)
        api("admin/backups/create", {}, expected=401)
        api("admin/backups/download/example.cnserver", expected=401)
        api("account/password", {}, expected=401)
        api("account/security", expected=401)
        for path in ("security/read", "email/start", "email/confirm", "login-methods", "key/create", "key/expiry", "key/revoke"):
            api("account/" + path, {}, expected=401)
        api("account/mcp", expected=401)
        api("account/mcp/enable", {"workspace_id": "missing", "ttl_minutes": 525600,
                                   "permissions": ["read", "write", "export"]}, expected=401)
        api("account/mcp/revoke", {}, expected=401)
        discovery = {"jsonrpc": "2.0", "method": "tools/list", "id": 1}
        api("/mcp", discovery, expected=401, csrf=False)
        api("/mcp", discovery, cookie="session=invalid", expected=403, csrf=False)
        registry = registry_snapshot()
    # No production test bypass for interactive challenges. Successful account
    # and vault operations run in the Rust integration tests on every build.
    env["CLOUDNOTES_PASSWORD"] = "unused"
    with server() as url:
        assert registry == registry_snapshot()
        assert challenge["id"] != api("captcha")["id"]
        api("session", expected=401)
        api("account/mcp", expected=401)
        api("/mcp", discovery, expected=401, csrf=False)
        api("login", login, expected=400)
    print("Passed: UI, CAPTCHA, API guards and persistent encrypted account registry")
finally:
    if args.binary:
        temp.cleanup()
    else:
        docker("volume", "rm", name)
