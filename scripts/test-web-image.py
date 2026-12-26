"""Smoke-test only a disposable Docker volume, on a random loopback port."""
import json
import os
import secrets
import subprocess
import sys
import time
from contextlib import contextmanager
from urllib.error import HTTPError
from urllib.request import Request, urlopen

image = sys.argv[1]
name = "cloudnotes-check-" + secrets.token_hex(8)
password = secrets.token_hex(16) + "Aa1!"
env = dict(os.environ, CLOUDNOTES_KEY=secrets.token_hex(32), CLOUDNOTES_PASSWORD=password)


def docker(*args):
    return subprocess.check_output(["docker", *args], env=env, text=True).strip()


@contextmanager
def container():
    docker("run", "-d", "--name", name, "--read-only", "--cap-drop=ALL",
           "--security-opt=no-new-privileges", "--tmpfs", "/tmp:rw,nosuid,nodev,noexec,mode=1777",
           "--health-interval=2s", "-v", name + ":/data", "-p", "127.0.0.1::8080",
           "-e", "CLOUDNOTES_KEY", "-e", "CLOUDNOTES_PASSWORD", image)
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


docker("volume", "create", name)
try:
    with container() as url:
        with urlopen(url + "/healthz", timeout=10) as response:
            assert response.status == 200
        assert docker("inspect", "-f", "{{.Config.User}}", name) == "10001:10001"
        with urlopen(url, timeout=10) as response:
            assert b'id="root"' in response.read()
        api("session", expected=401)
        api("rpc/get_security_status", {}, expected=401)
        api("login", {"password": password}, csrf=False, expected=403)
        api("login", {"password": password}, expected=422)
        challenge = api("captcha")
        assert set(challenge) == {"id", "image"}
        assert challenge["image"].startswith("data:image/png;base64,iVBOR")
        login = {"username": "admin", "password": password,
                 "captcha_id": challenge["id"], "answer": "not-a-number"}
        api("login", login, expected=400)
        api("login/verify", {"challenge": "invalid", "code": "000000"}, expected=400)
        api("admin/users", expected=401)
        api("admin/backups/create", {}, expected=401)
        api("admin/backups/download/example.cnserver", expected=401)
        api("account/password", {}, expected=401)
        api("account/mcp", expected=401)
        api("account/mcp/enable", {"workspace_id": "missing", "ttl_minutes": 525600,
                                   "permissions": ["read", "write", "export"]}, expected=401)
        api("account/mcp/revoke", {}, expected=401)
        discovery = {"jsonrpc": "2.0", "method": "tools/list", "id": 1}
        api("/mcp", discovery, expected=401, csrf=False)
        api("/mcp", discovery, cookie="session=invalid", expected=403, csrf=False)
        registry = docker("exec", name, "sha256sum", "/data/accounts.enc")
        docker("exec", name, "test", "-d", "/data/backups-web")
    # No production test bypass for interactive challenges. Successful account
    # and vault operations run in the Rust integration tests on every build.
    env["CLOUDNOTES_PASSWORD"] = "unused"
    with container() as url:
        assert registry == docker("exec", name, "sha256sum", "/data/accounts.enc")
        assert challenge["id"] != api("captcha")["id"]
        api("session", expected=401)
        api("account/mcp", expected=401)
        api("/mcp", discovery, expected=401, csrf=False)
        api("login", login, expected=400)
    print("Passed: UI, CAPTCHA, API guards and persistent encrypted account registry")
finally:
    docker("volume", "rm", name)
