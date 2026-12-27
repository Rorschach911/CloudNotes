import { Button, Input } from "@cloudnotes/ui";
import { ArrowRight, KeyRound, UserRound } from "lucide-react";
import { useState, type FormEvent } from "react";
import { CloudNotesLogo } from "@/CloudNotesLogo";
import { hint, useAction, useResource } from "@/features/account/shared";
import { SwitchConnection } from "@/features/connection/ConnectionGate";
import { remoteAddress } from "@/lib/connection";
import {
  loginWeb, readLoginKey, resetWebPassword, startPasswordReset, startRecoveryLogin,
  type RecoveryChallenge, type WebSessionUser,
} from "@/lib/web";
import { AppearanceMenu } from "./AppearanceMenu";
import { MathChallenge } from "./MathChallenge";

type Page = "login" | "reset" | "recovery";
type OnLogin = (user: WebSessionUser) => void;
const titles = { login: "登录个人笔记服务器", reset: "找回密码", recovery: "24 词恢复登录" };
const select = "h-9 w-full rounded-lg border border-[var(--cn-border-strong)] bg-[var(--cn-bg-surface)] px-2 text-sm text-[var(--cn-text-primary)]";

export function LoginForm({ onLogin, initialError }: { onLogin: OnLogin; initialError: string }) {
  const [page, setPage] = useState<Page>("login");
  const [username, setUsername] = useState("");
  const [error, setError] = useState(initialError);
  const address = remoteAddress();
  function navigate(next: Page) {
    setError("");
    if (next !== "login" && username.includes("@")) setUsername("");
    setPage(next);
  }
  const account = (
    <Input label={page === "login" ? "用户名或已绑定邮箱" : "用户名"} name="username" autoFocus
      autoComplete="username" autoCapitalize="none" spellCheck={false} required
      leftIcon={<UserRound size={15} />} value={username}
      onChange={(event) => { setError(""); setUsername(event.target.value); }} />
  );

  return (
    <main className="cn-auth-screen grid h-full place-items-center overflow-y-auto bg-[var(--cn-bg-app)] p-3 sm:p-5">
      <section className="cn-auth-card w-full min-w-0 max-w-sm space-y-4 rounded-2xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-4 shadow-lg sm:p-6">
        <div className="flex items-center gap-2.5">
          <CloudNotesLogo size={56} />
          <div className="flex-1">
            <h1 className="m-0 text-xl font-semibold">CloudNotes</h1>
            <p className={hint}>{titles[page]}</p>
          </div>
          <AppearanceMenu />
        </div>
        <SwitchConnection />
        {(address ? address.startsWith("http:") : !window.isSecureContext) &&
          <p className="text-xs text-[var(--cn-danger)]">当前连接未加密，建议改用 HTTPS。</p>}
        {error && <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>}
        {page === "login"
          ? <SignIn username={username.trim()} account={account} onLogin={onLogin} navigate={navigate} />
          : <Recover page={page} username={username.trim()} account={account} onLogin={onLogin}
              back={() => navigate("login")} />}
      </section>
    </main>
  );
}

function AuthenticatorCode() {
  return <Input label="Authenticator 动态验证码" name="code" inputMode="numeric" autoComplete="one-time-code"
    pattern="[0-9]{6}" maxLength={6} required placeholder="输入 6 位数字" />;
}

function LoginKeyInput() {
  const [paste, setPaste] = useState(false);
  return (
    <div className="space-y-1">
      {paste
        ? <Input label="登录密钥" type="password" name="key" autoComplete="off" required
            maxLength={256} spellCheck={false} placeholder="粘贴完整密钥" />
        : <label className="cn-input-field">
            <span className="cn-input-label">导入登录密钥文件（.cnkey）</span>
            <input type="file" name="key" accept=".cnkey,application/octet-stream,text/plain" required
              className="w-full min-w-0 truncate rounded-lg border border-[var(--cn-border)] p-2 text-xs file:mr-2 file:cursor-pointer file:text-[var(--cn-accent)]" />
          </label>}
      <button type="button" className="min-h-8 text-xs text-[var(--cn-accent)]" onClick={() => setPaste(!paste)}>
        {paste ? "改用密钥文件" : "改为粘贴密钥"}
      </button>
    </div>
  );
}

interface FormProps {
  username: string;
  account: React.ReactNode;
  onLogin: OnLogin;
}

function SignIn({ username, account, onLogin, navigate }: FormProps & { navigate: (page: Page) => void }) {
  const [method, setMethod] = useState("password");
  const [challenge, setChallenge] = useState("");
  const [answer, setAnswer] = useState("");
  const { run, busy, notice, clearNotice } = useAction();
  const captcha = useResource<{ id: string; image: string }>("captcha");
  const keyOnly = method === "key";

  function refresh() {
    setAnswer("");
    captcha.setData(undefined);
    void captcha.refresh();
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    void run(async () => {
      const code = String(data.get("code") ?? "").trim();
      if (!challenge && !keyOnly && (!username || !captcha.data || !answer)) return;
      const source = data.get("key");
      const key = source === null ? undefined : await readLoginKey(source);
      try {
        const result = await loginWeb(challenge
          ? { challenge, code }
          : keyOnly && key
            ? { username: "", key }
            : {
                username, captcha_id: captcha.data!.id, answer, key,
                password: data.has("password") ? String(data.get("password")) : undefined,
                code: code || undefined,
              });
        if ("challenge" in result) setChallenge(result.challenge);
        else onLogin(result);
      } catch (error) {
        if (!challenge && !keyOnly) refresh();
        throw error;
      }
    });
  }

  return (
    <form onSubmit={submit}>
      <fieldset disabled={busy} className="min-w-0 space-y-4">
        {challenge ? (
          <Input label="动态验证码或恢复码" name="code" autoFocus autoComplete="one-time-code"
            autoCapitalize="none" spellCheck={false} required
            hint="输入 Authenticator 的 6 位动态验证码，或使用一次性恢复码。" />
        ) : (
          <>
            <label className="cn-input-field">
              <span className="cn-input-label">登录方式</span>
              <select className={select} value={method}
                onChange={(event) => { setMethod(event.target.value); clearNotice(); }}>
                <optgroup label="单项验证">
                  <option value="password">密码</option>
                  <option value="totp">Authenticator</option>
                  <option value="key">登录密钥</option>
                </optgroup>
                <optgroup label="组合验证（两项均需通过）">
                  <option value="password+totp">密码 + Authenticator</option>
                  <option value="password+key">密码 + 登录密钥</option>
                  <option value="totp+key">Authenticator + 登录密钥</option>
                </optgroup>
              </select>
            </label>
            {!keyOnly && account}
            {method.includes("password") &&
              <Input label="登录密码" type="password" name="password" autoComplete="current-password" required
                leftIcon={<KeyRound size={15} />} />}
            {method.includes("totp") && <AuthenticatorCode />}
            {method.includes("key") && <LoginKeyInput />}
            {!keyOnly && <>
              <MathChallenge image={captcha.data?.image ?? ""} answer={answer} onAnswer={setAnswer}
                onRefresh={() => { clearNotice(); refresh(); }} disabled={busy || captcha.loading} />
              {captcha.notice}
            </>}
          </>
        )}
        {notice}
        <Button type="submit" variant="primary" size="lg" className="w-full" loading={busy}
          disabled={!challenge && !keyOnly && (!username || !answer || !captcha.data)}
          rightIcon={<ArrowRight size={16} />}>
          {challenge ? "验证并登录" : "登录"}
        </Button>
        {challenge
          ? <Button variant="ghost" className="w-full" onClick={() => {
              setChallenge("");
              clearNotice();
              refresh();
            }}>返回登录</Button>
          : <div className="flex flex-wrap justify-between gap-1">
              <Button variant="ghost" onClick={() => navigate("reset")}>找回密码</Button>
              <Button variant="ghost" onClick={() => navigate("recovery")}>恢复词登录</Button>
            </div>}
      </fieldset>
    </form>
  );
}

function Recover({ page, username, account, onLogin, back }: FormProps & {
  page: "reset" | "recovery"; back: () => void;
}) {
  const [method, setMethod] = useState("email");
  const [recovery, setRecovery] = useState<RecoveryChallenge>();
  const [challenge, setChallenge] = useState("");
  const [sent, setSent] = useState(false);
  const { run, busy, notice, clearNotice } = useAction();
  const reset = page === "reset";

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!username) return;
    const data = new FormData(event.currentTarget);
    void run(async () => {
      if (recovery) {
        const words = data.getAll("word").map((word) => String(word).trim());
        try {
          const result = await loginWeb({ username, challenge: recovery.challenge, words });
          if ("challenge" in result) throw new Error("恢复词验证未完成，请重新获取序号。");
          onLogin(result);
        } catch (error) {
          setRecovery(undefined);
          throw error;
        }
      } else if (!reset) {
        setRecovery(await startRecoveryLogin(username));
      } else if (challenge) {
        await resetWebPassword({ username, challenge, answer: String(data.get("answer")) });
        setSent(true);
      } else {
        const proof = method === "email"
          ? { method: "email" as const, email: String(data.get("email")).trim() }
          : { method: "totp" as const, code: String(data.get("code")).trim() };
        const result = await startPasswordReset({ username, ...proof });
        setChallenge(result.challenge);
      }
    });
  }

  if (sent) return (
    <>
      <p role="status" className="text-sm">新密码已发送到绑定邮箱，请查收并登录。</p>
      <Button className="w-full" variant="primary" onClick={back}>返回登录</Button>
    </>
  );

  return (
    <form onSubmit={submit}>
      <fieldset disabled={busy} className="min-w-0 space-y-4">
        {recovery ? (
          <>
            <p className={hint}>请从 <bdi>{username}</bdi> 的 24 词恢复套件中，按下方序号依次输入 3 个单词。</p>
            {recovery.positions.map((position, index) => (
              <Input key={position} label={`第 ${position} 个单词`} name="word" type="password"
                autoFocus={index === 0} autoComplete="off" autoCapitalize="none"
                spellCheck={false} maxLength={64} required pattern="[^ ]+" />
            ))}
          </>
        ) : challenge ? (
          <>
            <p className={hint}>验证码已发至 <bdi>{username}</bdi> 的绑定邮箱。验证通过后，新密码将发送到同一邮箱。</p>
            <Input label="邮箱验证码" name="answer" autoFocus autoComplete="one-time-code" inputMode="numeric"
              pattern="[0-9]{4}" maxLength={4} required placeholder="输入 4 位数字" />
            <Button size="sm" variant="ghost" onClick={() => { setChallenge(""); clearNotice(); }}>
              重新验证账号并获取验证码
            </Button>
          </>
        ) : (
          <>
            {account}
            {reset ? (
              <>
                <label className="cn-input-field">
                  <span className="cn-input-label">验证方式</span>
                  <select className={select} value={method}
                    onChange={(event) => { setMethod(event.target.value); clearNotice(); }}>
                    <option value="email">绑定邮箱</option>
                    <option value="totp">Authenticator</option>
                  </select>
                </label>
                {method === "email"
                  ? <Input label="绑定邮箱" name="email" type="email" autoComplete="email" required />
                  : <AuthenticatorCode />}
                <p className={hint}>信息匹配后，系统将向绑定邮箱发送 4 位验证码。</p>
              </>
            ) : <p className={hint}>请准备好 24 词恢复套件。系统会随机指定 3 个单词的位置。</p>}
          </>
        )}
        {notice}
        <Button type="submit" variant="primary" size="lg" className="w-full" loading={busy} disabled={!username}>
          {reset ? (challenge ? "验证并重置密码" : "发送邮箱验证码") : (recovery ? "验证并登录" : "获取单词序号")}
        </Button>
        <Button variant="ghost" className="w-full" onClick={back}>返回登录</Button>
      </fieldset>
    </form>
  );
}
