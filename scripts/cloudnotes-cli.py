#!/usr/bin/env python3
"""Interactive CloudNotes Web client. No token files, password arguments or redirects."""
import argparse
import base64
from contextlib import contextmanager
from datetime import datetime
from getpass import GetPassWarning, getpass
from hashlib import sha256
from http.client import HTTPConnection, HTTPSConnection, HTTPException
from http.cookies import CookieError, SimpleCookie
from io import BytesIO
from ipaddress import ip_address
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile
from urllib.parse import urlsplit
import warnings

try:
    from PIL import Image
except ImportError:
    sys.exit("请先安装 Pillow，参见 docs/Terminal.md。")


class ClientError(Exception):
    pass


def printable(text):
    # Device names come from arbitrary HTTP User-Agent values.
    return "".join(c if c.isprintable() else "?" for c in str(text))


def read_key_file(path):
    if not path.is_file() or path.stat().st_size > 256:
        raise ClientError("登录密钥文件无效。")
    with path.open("rb") as stream:
        data = stream.read(257)
    if len(data) > 256 or not re.fullmatch(rb"cnk1_[0-9a-f]{64}", data.strip()):
        raise ClientError("登录密钥格式无效。")
    return data.strip().decode("ascii")


def fingerprint(*fields):
    return sha256(json.dumps(fields).encode()).hexdigest()


def valid_username(value):
    return isinstance(value, str) and re.fullmatch(r"[\w.-]{2,40}", value)


class Client:
    def __init__(self, url):
        parts = urlsplit(url)
        host = parts.hostname
        if (not host or parts.username is not None or parts.path not in ("", "/")
                or parts.query or parts.fragment or "\\" in url or any(c.isspace() for c in url)):
            raise ClientError("请输入不含账号、路径或查询参数的服务地址。")
        self.https = parts.scheme == "https"
        if not self.https:
            if host == "localhost":
                host = "127.0.0.1"
            try:
                local = ip_address(host).is_loopback
            except ValueError:
                local = False
            if parts.scheme != "http" or not local:
                raise ClientError("必须使用 HTTPS，只有本机回环地址可使用 HTTP。")
        self.host, self.port = host, parts.port
        self.cookie = self.session = None
        port = self.port if self.port is not None else (443 if self.https else 80)
        self.server = fingerprint(parts.scheme, parts.hostname, port)

    @property
    def login_path(self):
        return Path.home() / ".cloudnotes-cli-logins" / (self.server + ".json")

    def last_login(self):
        try:
            hint = json.loads(self.login_path.read_text(encoding="utf-8"))
            if isinstance(hint, dict) and valid_username(hint.get("username")):
                if all(isinstance(hint.get(k), str) and hint[k] for k in ("path", "fingerprint", "owner")):
                    return hint
                return {"username": hint["username"]}
        except (OSError, RuntimeError, ValueError):
            pass  # Login must work even when preferences are unavailable.
        return {}

    def remember_login(self, account, key_file):
        # Only called once every requested factor succeeded. Never serialize the
        # session or any credential. Bind file identity to the selected server.
        username, user_id = account.get("username"), account.get("id")
        if not valid_username(username) or "challenge" in account:
            return
        hint = {"username": username}
        if (key_file and user_id and account.get("has_key") is not False
                and "key" in (account.get("login_methods") or ["key"])):
            hint.update(path=key_file["path"], fingerprint=key_file["fingerprint"],
                        owner=fingerprint(self.server, user_id))
            if isinstance(account.get("email"), str) and account["email"]:
                hint["email_hash"] = fingerprint(self.server, account["email"].lower())
        try:
            path = self.login_path
            path.parent.mkdir(mode=0o700, exist_ok=True)
            tmp = tempfile.NamedTemporaryFile(dir=path.parent, delete=False)
            try:
                with tmp:
                    tmp.write(json.dumps(hint).encode())
                os.replace(tmp.name, path)
            finally:
                Path(tmp.name).unlink(missing_ok=True)
        except (OSError, RuntimeError):
            print("本机无法保存登录偏好，下次请手动输入。", file=sys.stderr)

    @contextmanager
    def request(self, path, data=None):
        # Direct connection to the validated origin. Never follow a Location header.
        transport = HTTPSConnection if self.https else HTTPConnection
        conn = transport(self.host, self.port, timeout=130)
        headers = {"User-Agent": "CloudNotes CLI", "X-CloudNotes": "1"}
        if self.session:
            headers.update({"Cookie": self.cookie, "X-CloudNotes-Session": self.session})
        body = None
        if data is not None:
            headers["Content-Type"] = "application/json"
            body = json.dumps(data, ensure_ascii=False).encode()
        try:
            conn.request("GET" if data is None else "POST", "/api/" + path, body, headers)
            with conn.getresponse() as response:
                if 300 <= response.status < 400:
                    raise ClientError("已拒绝重定向，请直接使用最终的 HTTPS 服务地址。")
                if response.status != 200:
                    message = {
                        400: "验证失败或请求无效，请核对登录方式、凭据或 PIN。",
                        401: "会话已失效，请重新登录。",
                        403: "权限不足或请求被拒绝。",
                        404: "资源不存在，请检查服务版本和备份列表。",
                        429: "尝试次数过多，请稍后再试。",
                    }.get(response.status, "服务请求失败。")
                    if response.status == 429 and path in ("login", "login/verify"):
                        delay = (response.getheader("Retry-After") or "").strip(" \t")
                        if re.fullmatch(r"[0-9]{1,9}", delay) and int(delay) > 0:
                            message = f"请在 {int(delay)} 秒后重试。"
                    raise ClientError(f"HTTP {response.status}  {message}")
                yield response
        finally:
            conn.close()

    def api(self, path, data=None):
        with self.request(path, data) as response:
            payload = response.read(2_000_001)
            if len(payload) > 2_000_000 or response.headers.get_content_type() != "application/json":
                raise ClientError("服务器响应无效。")
            value = json.loads(payload)
            if path in ("login", "login/verify", "login/recovery") and "challenge" not in value:
                cookie = SimpleCookie(response.getheader("Set-Cookie", "")).get("cn_session")
                if not cookie or (cookie["secure"] and not self.https):
                    raise ClientError("未收到可用的会话 Cookie，请检查 HTTPS 配置。")
                session = value["session_id"]
                if not (re.fullmatch(r"[0-9a-f]{64}", cookie.value)
                        and re.fullmatch(r"[0-9a-f]{32}", session)):
                    raise ClientError("会话凭据格式无效。")
                self.cookie, self.session = "cn_session=" + cookie.value, session
            return value

    def sign_in(self, method, key_file):
        previous = self.last_login()
        default = previous.get("username", "")
        if method != "key":
            label = "用户名" if method == "words" else "用户名或已验证邮箱"
            label += f"（回车使用 {default}）" if default else ""
            username = input(label + "：").strip() or default
        if method == "words":
            challenge = self.api("login/recovery/start", {"username": username})
            positions = challenge["positions"]
            if (not isinstance(positions, list) or len(positions) != 3
                    or not all(type(pos) is int and 1 <= pos <= 24 for pos in positions)
                    or sorted(set(positions)) != positions):
                raise ClientError("恢复词序号无效。")
            words = [getpass(f"第 {pos} 个恢复词：").strip() for pos in positions]
            account = self.api("login/recovery", {
                "username": username, "challenge": challenge["challenge"], "words": words,
            })
            same_owner = previous.get("owner") == fingerprint(self.server, account.get("id"))
            self.remember_login(account, previous if same_owner else None)
            return account, None

        credentials = {}
        if method != "key":
            credentials["username"] = username
            if "password" in method:
                credentials["password"] = getpass("登录密码：")
            while True:
                challenge = self.api("captcha")
                show_captcha(challenge["image"])
                answer = input("加法结果（回车换题）：").strip()
                if answer:
                    break
            credentials.update(captcha_id=challenge["id"], answer=answer)
        selected = None

        def read_key():
            nonlocal selected
            if key_file is not None:
                path = key_file.resolve()
                key = read_key_file(path)
                selected = {"path": str(path), "fingerprint": fingerprint(self.server, key)}
                return key
            name = credentials.get("username", default).lower()
            saved = previous.get("path")
            matches = name == default.lower() or fingerprint(self.server, name) == previous.get("email_hash")
            if saved and matches:
                try:
                    path = Path(saved)
                    if path.is_absolute():
                        key = read_key_file(path)
                        if fingerprint(self.server, key) == previous.get("fingerprint"):
                            selected = previous
                            print(f"已加载 {default} 的密钥文件。可用 --key-file 更换或用 forget 遗忘。", file=sys.stderr)
                            return key
                except (ClientError, OSError, ValueError):
                    pass
                print("已记住的密钥文件不可用或已变化，请粘贴密钥或重新指定 --key-file。", file=sys.stderr)
            key = getpass("登录密钥：").strip()
            if not re.fullmatch(r"cnk1_[0-9a-f]{64}", key):
                raise ClientError("登录密钥格式无效。")
            return key

        if "key" in method:
            credentials["key"] = read_key()
        if "totp" in method:
            credentials["code"] = getpass("Authenticator 六位动态验证码：").strip()
            if not re.fullmatch(r"[0-9]{6}", credentials["code"]):
                raise ClientError("动态验证码必须为 6 位数字。")
        account = self.api("login", credentials)
        if "challenge" in account:
            # Legacy servers only issue a challenge for password + TOTP.
            next_method = account.get("next_method", "totp")
            verify = {"challenge": account["challenge"]}
            if next_method in method.split("+"):
                raise ClientError("服务器重复请求已提供的登录方式。")
            if next_method == "totp":
                prompt = "Authenticator 动态验证码或一次性恢复码：" if "password" in credentials else "Authenticator 六位动态验证码："
                verify["code"] = getpass(prompt).strip()
            elif next_method == "password":
                credentials["password"] = verify["password"] = getpass("登录密码：")
            elif next_method == "key":
                verify["key"] = read_key()
            else:
                raise ClientError("服务器返回了未知的登录方式。")
            account = self.api("login/verify", verify)
            if "challenge" in account:
                raise ClientError("服务器重复请求二次验证。")
        if selected is previous and previous.get("owner") != fingerprint(self.server, account.get("id")):
            raise ClientError("登录账号与已记住的账号不符，请重新指定 --key-file。")
        self.remember_login(account, selected)
        return account, credentials.get("password")

    def change_password(self, password):
        print("请更改登录密码。至少 12 个字符，包含大写、小写、数字和标点中的至少三类。")
        print("修改成功后其他设备将退出此账号。")
        password = password or getpass("当前登录密码：")
        new = getpass("新账号密码：")
        if new == password or new != getpass("再次输入新密码："):
            raise ClientError("新密码须与原密码不同，两次输入须一致。")
        account = self.api("account/password", {"password": password, "new_password": new})
        print("账号密码已修改。")
        return account

    def unlock(self):
        status = self.api("rpc/get_security_status", {})
        first = not status["initialized"]
        if first and not sys.stdout.isatty():
            raise ClientError("首次设置 PIN 将显示一次性恢复词，请在交互终端运行并关闭输出重定向。")
        if not first and not status["pin_only"]:
            raise ClientError("请先在 CloudNotes 客户端完成旧版保险库的 PIN 迁移。")
        if not first and status.get("lock_state") == "unlocked":
            return
        pin = getpass("设置 6 位 PIN：" if first else "6 位 PIN：")
        if not re.fullmatch(r"[0-9]{6}", pin):
            raise ClientError("PIN 必须为 6 位数字。")
        if first:
            if pin != getpass("确认 PIN："):
                raise ClientError("两次输入的 PIN 不一致。")
            result = self.api("rpc/init_pin_security", {"input": {"pin": pin}})
            words = result["recovery_words"]
            if not isinstance(words, list) or len(words) != 24:
                raise ClientError("服务器返回的恢复套件无效。")
            print("24 个恢复词只显示一次，请按序离线保存，切勿分享。")
            for start in range(0, 24, 4):
                print("  ".join(f"{i+1:02}. {printable(words[i])}" for i in range(start, start+4)))
            input("确认已保存恢复词后按回车继续。")
            status = result["status"]
        else:
            status = self.api("rpc/unlock_with_pin", {"pin": pin})
        if status["lock_state"] != "unlocked":
            raise ClientError("PIN 解锁未完成。")

    def login(self, action, method, key_file, everyone=False):
        account, password = self.sign_in(method, key_file)
        if (everyone or action == "backup") and not account["admin"]:
            raise ClientError("此操作需要管理员账号。")
        forced = account["must_change"]
        if forced:
            account = self.change_password(password)
        if action != "login":
            self.unlock()
        if action == "password" and not forced:
            account = self.change_password(password)
        return account

    def devices(self, everyone):
        for device in self.api("admin/devices" if everyone else "devices"):
            when = datetime.fromtimestamp(device["last_active"] / 1000).astimezone()
            marker = "当前" if device["current"] else "    "
            print(marker, when.strftime("%Y-%m-%d %H:%M:%S %z"),
                  printable(device["username"]), printable(device["device"]))

    def backup(self, directory, latest):
        if not directory.is_dir():
            raise ClientError("请指定已存在的备份下载目录。")
        status = self.api("admin/backups") if latest else self.api("admin/backups/create", {})
        if not status["backups"]:
            raise ClientError("服务器尚无备份，请去掉 --latest 创建一份。")
        entry = status["backups"][0]
        name, size = entry["name"], entry["size"]
        if not re.fullmatch(r"cloudnotes-[0-9]+\.cnserver", name) or not isinstance(size, int) or size <= 0:
            raise ClientError("无效的备份元数据。")
        target = directory / name
        if target.exists():
            raise ClientError("目标文件已存在，请选择其他下载目录。")
        with self.request("admin/backups/download/" + name) as source:
            if source.length != size or source.headers.get_content_type() != "application/octet-stream":
                raise ClientError("备份响应的格式或长度无效。")
            # Publish only complete files, without overwriting an existing download.
            with tempfile.NamedTemporaryFile(dir=directory) as tmp:
                shutil.copyfileobj(source, tmp, length=1024 * 1024)
                if tmp.tell() != size:
                    raise ClientError("下载未完成，请使用 --latest 重试。")
                tmp.flush()
                os.fsync(tmp.fileno())
                os.link(tmp.name, target)
        print("整站加密备份已保存", printable(target), f"({size} 字节)")


def show_captcha(uri):
    prefix = "data:image/png;base64,"
    if not uri.startswith(prefix):
        raise ClientError("图片验证码格式无效。")
    raw = base64.b64decode(uri[len(prefix):], validate=True)
    with Image.open(BytesIO(raw), formats=["PNG"]) as image:
        if image.size != (176, 56):
            raise ClientError("图片验证码尺寸无效。")
        width = max(32, min(72, shutil.get_terminal_size().columns - 2))
        height = round(width * image.height / image.width / 2)
        pixels = image.convert("L").resize((width, height), Image.Resampling.BOX)
        shades = " ░▒▓█"
        for y in range(height):
            print("".join(shades[min(4, (255 - pixels.getpixel((x, y))) // 45)] for x in range(width)))


def main():
    parser = argparse.ArgumentParser(description="交互登录 CloudNotes，操作完成后自动注销。")
    parser.add_argument("url", help="服务根地址，如 https://notes.example.com")
    parser.add_argument("action", choices=("login", "devices", "password", "backup", "forget"), nargs="?",
                        default="devices", help="默认查看设备。forget 仅清除本机对该服务器的登录记忆")
    parser.add_argument("--method", default="password",
                        choices=("password", "totp", "key", "password+totp", "password+key", "totp+key", "words"),
                        help="首先使用的登录方式，默认使用密码")
    parser.add_argument("--key-file", type=Path, help="指定 .cnkey 文件，省略时优先复用上次验证成功的文件")
    parser.add_argument("--all", action="store_true", help="管理员查看全部账号的登录设备")
    parser.add_argument("--latest", action="store_true", help="下载已有最新备份，不创建新备份")
    parser.add_argument("--output", type=Path, help="已存在的备份下载目录，默认为当前目录")
    args = parser.parse_args()
    if ((args.all and args.action != "devices") or ((args.latest or args.output) and args.action != "backup")
            or (args.key_file and (args.method == "words" or args.action == "forget"))):
        parser.error("请检查操作与参数是否匹配。")
    client = Client(args.url)
    if args.action == "forget":
        client.login_path.unlink(missing_ok=True)
        print("已遗忘该服务器的账号和密钥文件路径，原密钥文件保留。")
        return
    if not sys.stdin.isatty():
        raise ClientError("请在交互终端中登录，密码不接受管道输入。")
    warnings.simplefilter("error", GetPassWarning)
    try:
        account = client.login(args.action, args.method, args.key_file, args.all)
        if args.action == "login":
            print("登录验证成功", printable(account["username"]))
        elif args.action == "devices":
            client.devices(args.all)
        elif args.action == "backup":
            client.backup(args.output or Path.cwd(), args.latest)
    finally:
        if client.session:
            try:
                client.api("logout", {})
            except (ClientError, OSError, HTTPException, ValueError):
                print("未能确认注销，请在 Web 端检查设备列表并撤销该会话。", file=sys.stderr)
            finally:
                client.cookie = client.session = None


if __name__ == "__main__":
    try:
        main()
    except ClientError as error:
        sys.exit(str(error))
    except (EOFError, KeyboardInterrupt):
        sys.exit("已取消。")
    except GetPassWarning:
        sys.exit("当前终端无法隐藏密码输入，请使用交互终端。")
    except (HTTPException, CookieError, OSError, ValueError, KeyError, TypeError, OverflowError, Image.DecompressionBombError):
        sys.exit("连接、TLS 证书、服务器响应或文件读写异常。请检查服务地址和输出目录。")
