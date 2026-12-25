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
password = secrets.token_hex(16)
master = secrets.token_hex(16)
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
    headers = {"Content-Type": "application/json", "Cookie": cookie}
    if csrf:
        headers["X-CloudNotes"] = "1"
    body = None if data is None else json.dumps(data).encode()
    try:
        response = urlopen(Request(url + "/api/" + path, body, headers), timeout=60)
    except HTTPError as exc:
        response = exc
    with response:
        if response.status != expected:
            raise AssertionError(f"{path} returned {response.status}, expected {expected}")
        if expected != 200:
            return
        if path == "login":
            value = response.headers["Set-Cookie"]
            assert "HttpOnly" in value and "SameSite=Strict" in value
            return value.split(";")[0]
        assert response.headers["Cache-Control"] == "no-store"
        return json.load(response)


def rpc(cmd, args=None):
    return api("rpc/" + cmd, args or {}, session)


docker("volume", "create", name)
try:
    with container() as url:
        with urlopen(url, timeout=10) as response:
            assert b'id="root"' in response.read()
        api("session", expected=401)
        api("rpc/get_security_status", {}, expected=401)
        api("login", {"password": password}, csrf=False, expected=403)
        api("login", {"password": "incorrect"}, expected=401)
        session = api("login", {"password": password})
        ws = rpc("init_master_security", {"input": {
            "master_password": master, "enable_biometric": False, "enable_keychain": False,
        }})["default_workspace_id"]
        page = rpc("create_page", {"input": {
            "workspace_id": ws, "node_type": "document", "title": "Smoke test",
        }})
        previous = session
        session = api("login", {"password": password})
        api("rpc/list_workspaces", {}, previous, expected=401)
        assert rpc("get_security_status")["lock_state"] == "deep_locked"
        api("rpc/get_page_tree", {"workspaceId": ws}, session, expected=423)
    with container() as url:
        api("session", cookie=session, expected=401)
        session = api("login", {"password": password})
        assert rpc("get_security_status")["lock_state"] == "deep_locked"
        rpc("unlock_with_password", {"masterPassword": master})
        tree = rpc("get_page_tree", {"workspaceId": ws})
        assert any(item["id"] == page["id"] and item["title"] == "Smoke test" for item in tree)
        api("logout", {}, session)
        api("session", cookie=session, expected=401)
    print("Passed: static UI, auth, session isolation, vault lock and container replacement")
finally:
    docker("volume", "rm", name)
