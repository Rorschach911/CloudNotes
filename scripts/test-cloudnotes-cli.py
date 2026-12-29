"""Exercise terminal login and PIN prompts without a real account or network."""
from contextlib import redirect_stderr, redirect_stdout
import importlib.util
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import call, Mock, patch

spec = importlib.util.spec_from_file_location("cloudnotes_cli", Path(__file__).with_name("cloudnotes-cli.py"))
cli = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cli)

ACCOUNT = {"id": "u1", "username": "alice", "admin": True, "must_change": False}
LOCKED = {"initialized": True, "pin_only": True, "lock_state": "deep_locked"}
UNLOCKED = {"lock_state": "unlocked"}
KEY = "cnk1_" + "a" * 64


class Terminal(StringIO):
    def isatty(self):
        return True


class ClientTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        home = patch.object(Path, "home", return_value=self.home)
        home.start()
        self.addCleanup(home.stop)
        self.client = cli.Client("https://notes.example.org")
        self.client.api = Mock()

    def test_login_retry_after_reports_seconds_without_resubmitting(self):
        for path, delay, expected in [
            ("login", "7", "请在 7 秒后重试。"),
            ("login/verify", "1800", "请在 1800 秒后重试。"),
            ("login", None, "尝试次数过多，请稍后再试。"),
            ("login", "0", "尝试次数过多，请稍后再试。"),
            ("login/verify", "-1", "尝试次数过多，请稍后再试。"),
            ("login", "2\x1b[1m", "尝试次数过多，请稍后再试。"),
            ("account/password", "7", "尝试次数过多，请稍后再试。"),
        ]:
            with self.subTest(path=path, delay=delay), patch.object(cli, "HTTPSConnection") as transport:
                conn = transport.return_value
                response = conn.getresponse.return_value.__enter__.return_value
                response.status = 429
                response.getheader.side_effect = {"Retry-After": delay}.get
                with self.assertRaises(cli.ClientError) as caught:
                    with self.client.request(path, {"password": "test"}):
                        self.fail("Unexpected successful login")
                self.assertEqual(str(caught.exception), f"HTTP 429  {expected}")
                conn.request.assert_called_once()
                conn.close.assert_called_once()

    def test_verified_login_does_not_prompt_for_pin_again(self):
        self.client.api.return_value = {**LOCKED, **UNLOCKED}
        with patch.object(cli, "getpass") as prompt:
            self.client.unlock()
            prompt.assert_not_called()
        self.client.api.assert_called_once_with("rpc/get_security_status", {})

    def test_first_use_displays_the_kit_once_and_locked_sessions_require_pin(self):
        words = [f"word{i:02}" for i in range(1, 25)]
        self.client.api.side_effect = [
            {"initialized": False}, {"recovery_words": words, "status": UNLOCKED}, LOCKED, UNLOCKED,
        ]
        terminal = Terminal()
        with redirect_stdout(terminal), patch.object(cli, "getpass", return_value="012345"), patch("builtins.input"):
            self.client.unlock()
            self.client.unlock()
        for index, word in enumerate(words, 1):
            self.assertEqual(terminal.getvalue().count(f"{index:02}. {word}"), 1)
        self.assertNotIn("012345", terminal.getvalue())
        self.assertEqual(self.client.api.call_args_list, [
            call("rpc/get_security_status", {}),
            call("rpc/init_pin_security", {"input": {"pin": "012345"}}),
            call("rpc/get_security_status", {}),
            call("rpc/unlock_with_pin", {"pin": "012345"}),
        ])

    def test_redirected_output_and_invalid_pins_cannot_initialize_a_new_account(self):
        self.client.api.return_value = {"initialized": False}
        with redirect_stdout(StringIO()), self.assertRaises(cli.ClientError):
            self.client.unlock()
        for pins in (["１２３４５６"], ["0001"], ["123456", "654321"]):
            with redirect_stdout(Terminal()), patch.object(cli, "getpass", side_effect=pins):
                with self.assertRaises(cli.ClientError):
                    self.client.unlock()
        self.assertEqual(self.client.api.call_args_list, [call("rpc/get_security_status", {})] * 4)

    def test_password_change_requires_unlock_except_when_forced(self):
        for forced in (True, False):
            with self.subTest(forced=forced):
                self.client.sign_in = Mock(return_value=({**ACCOUNT, "must_change": forced}, "initial"))
                change = call("account/password", {"password": "initial", "new_password": "Example-Pass-42"})
                unlock = [call("rpc/get_security_status", {}), call("rpc/unlock_with_pin", {"pin": "654321"})]
                passwords = ["Example-Pass-42"] * 2
                self.client.api = Mock(side_effect=[ACCOUNT, LOCKED, UNLOCKED] if forced else [LOCKED, UNLOCKED, ACCOUNT])
                inputs = passwords + ["654321"] if forced else ["654321"] + passwords
                with redirect_stdout(Terminal()), patch.object(cli, "getpass", side_effect=inputs):
                    self.client.login("password", "password", None)
                self.assertEqual(self.client.api.call_args_list, [change] + unlock if forced else unlock + [change])

    def test_login_with_a_key_file_creates_only_a_session(self):
        self.client.api.return_value = ACCOUNT
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "login.cnkey"
            path.write_text(KEY + "\n")
            self.assertEqual(self.client.login("login", "key", path), ACCOUNT)
        self.client.api.assert_called_once_with("login", {"key": KEY})

    def test_key_and_totp_are_submitted_together_without_a_password(self):
        self.client.api.side_effect = [{"id": "test", "image": "captcha"}, ACCOUNT]
        with patch("builtins.input", side_effect=["alice@example.org", "11"]), patch.object(cli, "show_captcha"), \
                patch.object(cli, "getpass", side_effect=[KEY, "012345"]):
            self.client.login("login", "totp+key", None)
        self.client.api.assert_called_with("login", {
            "username": "alice@example.org", "captcha_id": "test", "answer": "11", "key": KEY, "code": "012345",
        })

    def test_key_first_prompts_for_only_the_required_second_factor(self):
        for method, field, value in [("password", "password", "Example-Pass-42"), ("totp", "code", "012345")]:
            self.client.api.side_effect = [{"challenge": "test", "next_method": method}, ACCOUNT]
            with patch.object(cli, "getpass", side_effect=[KEY, value]):
                self.assertEqual(self.client.sign_in("key", None), (ACCOUNT, value if field == "password" else None))
            self.client.api.assert_called_with("login/verify", {"challenge": "test", field: value})

    def test_password_then_key_uses_a_file_only_at_the_requested_step(self):
        self.client.api.side_effect = [{"id": "a", "image": "b"}, {"challenge": "test", "next_method": "key"}, ACCOUNT]
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "login.cnkey"
            path.write_text(KEY)
            with patch("builtins.input", side_effect=["alice", "11"]), patch.object(cli, "show_captcha"), patch.object(cli, "getpass", side_effect=["pw"]):
                self.assertEqual(self.client.sign_in("password", path), (ACCOUNT, "pw"))
        self.assertEqual(self.client.api.call_args_list, [
            call("captcha"), call("login", {"username":"alice","password":"pw","captcha_id":"a","answer":"11"}),
            call("login/verify", {"challenge":"test","key":KEY}),
        ])

    def test_reuses_verified_file_across_runs_for_the_same_server_and_account(self):
        path = self.home / "login.cnkey"
        path.write_text(KEY)
        account = {**ACCOUNT, "email": "alice@example.org", "session_id": "session-secret"}
        self.client.api.side_effect = [{"challenge": "test", "next_method": "password"}, account]
        with patch.object(cli, "getpass", return_value="password-secret"):
            self.client.sign_in("key", path)
        saved = self.client.login_path.read_text()
        for private in (KEY, "password-secret", "session-secret", "alice@example.org"):
            self.assertNotIn(private, saved)

        again = cli.Client("https://NOTES.example.org:443/")
        again.api = Mock(return_value=account)
        with patch.object(cli, "getpass") as prompt, redirect_stderr(StringIO()) as notice:
            again.sign_in("key", None)
            prompt.assert_not_called()
        self.assertIn("alice", notice.getvalue())
        self.assertNotIn(KEY, notice.getvalue())
        again.api.assert_called_once_with("login", {"key": KEY})
        for username in ("", "Alice@example.org"):
            again.api = Mock(side_effect=[{"id": "a", "image": "b"}, {"challenge": "c", "next_method": "key"}, account])
            with patch("builtins.input", side_effect=[username, "11"]) as question, patch.object(cli, "show_captcha"), \
                    patch.object(cli, "getpass", side_effect=["password-secret"]), redirect_stderr(StringIO()):
                again.sign_in("password", None)
            self.assertIn("alice", question.call_args_list[0].args[0])
            self.assertEqual(again.api.call_args_list[1].args[1]["username"], username or "alice")
            again.api.assert_called_with("login/verify", {"challenge": "c", "key": KEY})

    def test_does_not_reuse_a_file_for_other_origins_or_accounts_or_after_a_failed_import(self):
        path = self.home / "login.cnkey"
        path.write_text(KEY)
        self.client.api.side_effect = [{"challenge": "test", "next_method": "totp"}, cli.ClientError("invalid")]
        with patch.object(cli, "getpass", return_value="123456"), self.assertRaises(cli.ClientError):
            self.client.sign_in("key", path)
        self.assertFalse(self.client.login_path.exists())
        self.client.api = Mock(return_value=ACCOUNT)
        self.client.sign_in("key", path)
        pasted = "cnk1_" + "b" * 64
        other = cli.Client("https://notes.example.org:444")
        other.api = Mock(return_value=ACCOUNT)
        with patch.object(cli, "getpass", return_value=pasted):
            other.sign_in("key", None)
        other.api.assert_called_once_with("login", {"key": pasted})
        self.assertNotIn(pasted, other.login_path.read_text())
        self.client.api = Mock(side_effect=[{"id": "a", "image": "b"}, {**ACCOUNT, "username": "bob", "id": "u2"}])
        with patch("builtins.input", side_effect=["bob", "11"]), patch.object(cli, "show_captcha"), \
                patch.object(cli, "getpass", side_effect=["pw", pasted]):
            self.client.sign_in("password+key", None)
        self.assertEqual(self.client.api.call_args.args[1]["key"], pasted)
        saved = self.client.login_path.read_text()
        self.assertIn("bob", saved)
        self.assertNotIn("login.cnkey", saved)

    def test_changed_or_missing_key_file_falls_back_to_paste_and_can_be_replaced_and_forgotten(self):
        path = self.home / "login.cnkey"
        replacement = self.home / "new.cnkey"
        replacement.write_text("cnk1_" + "b" * 64)
        self.client.api.return_value = ACCOUNT
        for missing in (True, False):
            path.write_text(KEY)
            self.client.sign_in("key", path)
            if missing:
                path.unlink()
            else:
                path.write_text(replacement.read_text())
            with patch.object(cli, "getpass", return_value=KEY) as prompt, redirect_stderr(StringIO()):
                self.client.sign_in("key", None)
            prompt.assert_called_once()
            self.client.api.assert_called_with("login", {"key": KEY})
        self.client.sign_in("key", path)
        self.client.sign_in("key", replacement)
        self.assertIn("new.cnkey", self.client.login_path.read_text())
        with patch.object(cli.sys, "argv", ["cli", "https://notes.example.org", "forget"]), \
                patch.object(cli.Client, "api") as api, redirect_stdout(StringIO()):
            cli.main()
            api.assert_not_called()
        self.assertFalse(self.client.login_path.exists())
        self.assertTrue(replacement.is_file())

    def test_recovery_keeps_a_valid_file_but_cannot_transfer_it_to_a_new_account(self):
        path = self.home / "login.cnkey"
        path.write_text(KEY)
        challenge = {"positions": [1, 3, 24], "challenge": "test"}
        other = {**ACCOUNT, "id": "u2"}
        self.client.api.side_effect = [ACCOUNT, challenge, ACCOUNT, other, challenge, other]
        self.client.sign_in("key", path)
        with patch("builtins.input", return_value=""), patch.object(cli, "getpass", return_value="word"):
            self.client.sign_in("words", None)
            self.client.api.assert_any_call("login/recovery/start", {"username": "alice"})
            with self.assertRaisesRegex(cli.ClientError, "账号不符"), redirect_stderr(StringIO()):
                self.client.sign_in("key", None)
            self.client.sign_in("words", None)
            self.assertNotIn("login.cnkey", self.client.login_path.read_text())

    def test_unavailable_login_storage_does_not_block_login(self):
        with patch.object(Path, "home", return_value=self.home / "missing" / "home"), redirect_stderr(StringIO()):
            client = cli.Client("https://notes.example.org")
            client.api = Mock(return_value=ACCOUNT)
            with patch.object(cli, "getpass", return_value=KEY):
                self.assertEqual(client.sign_in("key", None), (ACCOUNT, None))

    def test_recovery_requests_only_three_distinct_ordered_positions(self):
        for positions in ([1, 1, 3], [1, 2, 3, 4], [1, 2, 25], [3, 2, 1]):
            self.client.api.return_value = {"positions": positions}
            with patch("builtins.input", return_value="alice"), self.assertRaises(cli.ClientError):
                self.client.login("login", "words", None)
        words = ["first", "third", "last"]
        self.client.api.side_effect = [{"positions": [1, 3, 24], "challenge": "test"}, ACCOUNT]
        with patch("builtins.input", return_value="alice"), patch.object(cli, "getpass", side_effect=words):
            self.client.login("login", "words", None)
        self.client.api.assert_called_with("login/recovery", {"username": "alice", "challenge": "test", "words": words})


if __name__ == "__main__":
    unittest.main()
