import { Button, Input } from "@cloudnotes/ui";
import { ArrowRight, Check, CircleCheck, FileKey, Fingerprint, KeyRound, LockKeyhole, Smartphone, UserRound } from "lucide-react";
import { useCallback, useEffect, useReducer, useRef, useState, type FormEvent } from "react";
import { CloudNotesLogo } from "@/CloudNotesLogo";
import { hint, useAction, useResource } from "@/features/account/shared";
import { SwitchConnection } from "@/features/connection/ConnectionGate";
import { OfflineAccess } from "@/features/connection/OfflineAccess";
import {
  biometricLabel,
  forgetRemoteBiometric,
  getBiometricCapability,
  getRemoteBiometric,
  isBiometricCanceled,
  loginWithBiometric,
  type BiometricCapability,
  type RemoteBiometricInfo,
} from "@/lib/biometric";
import { nativeShell, remoteAddress } from "@/lib/connection";
import { formatAppError, parseAppError } from "@/lib/ipc";
import { canRememberKey, forgetLogin, lastLogin, rememberLogin, watchLogin, type LastLogin } from "@/lib/loginMemory";
import {
  loginWeb, readLoginKey, resetWebPassword, startPasswordReset, startRecoveryLogin,
  type LoginChallenge, type LoginMethod, type RecoveryChallenge, type WebSessionUser,
} from "@/lib/web";
import { AppearanceMenu } from "./AppearanceMenu";
import { MathChallenge } from "./MathChallenge";
import { useBiometricAutoPrompt } from "./useBiometricAutoPrompt";
import "./ServerLogin.css";

type Page = "login" | "reset" | "recovery";
type OnLogin = (user: WebSessionUser) => void;
const titles = { login: "登录个人笔记服务器", reset: "找回密码", recovery: "24 词恢复登录" };
const select = "h-9 w-full rounded-lg border border-[var(--cn-border-strong)] bg-[var(--cn-bg-surface)] px-2 text-sm text-[var(--cn-text-primary)]";

export function LoginForm({
  onLogin,
  initialError,
  allowAutoPromptOnMount = true,
}: {
  onLogin: OnLogin;
  initialError: string;
  /** 冷启动进入登录页允许在前台聚焦时自动唤起；运行中退出登录或会话过期退回登录页则不立即弹出 */
  allowAutoPromptOnMount?: boolean;
}) {
  const [page, setPage] = useState<Page>("login");
  const [saved, setSaved] = useState(() => lastLogin());
  const [revision, resetSignIn] = useReducer((n: number) => n + 1, 0);
  const [username, setUsername] = useState(saved?.identifier ?? "");
  const [error, setError] = useState(initialError);
  const address = remoteAddress();
  const [bioCap, setBioCap] = useState<BiometricCapability | null>(null);
  const [bioInfo, setBioInfo] = useState<RemoteBiometricInfo | null>(null);
  const [bioDismissed, setBioDismissed] = useState(false);
  const [bioBusy, setBioBusy] = useState(false);
  const [bioCanceled, setBioCanceled] = useState(false);
  const bioInFlight = useRef(false);

  useEffect(() => {
    if (!nativeShell() || !address) return;
    let active = true;
    void Promise.all([getBiometricCapability(), getRemoteBiometric(address)]).then(([cap, info]) => {
      if (!active) return;
      setBioCap(cap);
      setBioInfo(cap.available ? info : null);
    });
    return () => { active = false; };
  }, [address]);

  const runBiometricLogin = useCallback(async () => {
    if (!address || bioInFlight.current) return;
    bioInFlight.current = true;
    setBioBusy(true);
    setBioCanceled(false);
    setError("");
    try {
      const result = await loginWithBiometric(address);
      try {
        await rememberLogin(result, saved?.method ?? "password", result.username);
      } catch {
        // 记住登录信息失败不应阻断已成功的生物认证登录
      }
      onLogin(result);
    } catch (err) {
      if (isBiometricCanceled(err)) {
        setBioCanceled(true);
      } else {
        setError(formatAppError(err));
        const latest = await getRemoteBiometric(address);
        setBioInfo(latest);
        if (!latest) setBioDismissed(true);
      }
      bioInFlight.current = false;
      setBioBusy(false);
    }
  }, [address, onLogin, saved?.method]);

  const showBiometricView = page === "login" && Boolean(bioCap?.available && bioInfo) && !bioDismissed;

  const { markPrompted } = useBiometricAutoPrompt({
    enabled: showBiometricView && Boolean(address),
    scope: address,
    allowOnMount: allowAutoPromptOnMount,
    onTrigger: runBiometricLogin,
  });

  useEffect(() => watchLogin(address, current => {
    // A different tab may have logged in. Discard any in-progress proof or challenge.
    resetSignIn();
    setSaved(current);
    setPage("login");
    setUsername(current?.identifier ?? "");
    setError("");
  }), [address]);
  function navigate(next: Page) {
    setError("");
    if (next !== "login" && username.includes("@")) setUsername(username === saved?.identifier ? saved.username : "");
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
      <section className="cn-auth-card cn-server-login w-full min-w-0 max-w-[25rem] space-y-4 rounded-2xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-4 shadow-lg sm:p-6">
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
        {showBiometricView && bioInfo ? (
          <div className="space-y-4">
            <div className="flex flex-col items-center rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] px-4 py-5 text-center">
              <div className="mb-3 flex h-14 w-14 items-center justify-center rounded-full bg-[var(--cn-accent-soft)] text-[var(--cn-accent)]">
                <Fingerprint size={30} aria-hidden />
              </div>
              <p className="m-0 text-sm font-semibold text-[var(--cn-text-primary)]">
                <bdi>{bioInfo.username}</bdi>
              </p>
              <p className="mt-1 mb-0 text-xs text-[var(--cn-text-secondary)]">
                {bioCanceled
                  ? `已暂停${biometricLabel(bioCap)}，可重新验证或关闭后切换账号 / 服务器`
                  : `已在此设备绑定${biometricLabel(bioCap)}，无需输入密码`}
              </p>
            </div>
            <Button
              type="button"
              variant="primary"
              size="lg"
              className="w-full"
              loading={bioBusy}
              leftIcon={<Fingerprint size={18} />}
              onClick={() => {
                markPrompted();
                void runBiometricLogin();
              }}
            >
              使用{biometricLabel(bioCap)}登录
            </Button>
            <Button
              type="button"
              variant="ghost"
              className="w-full"
              disabled={bioBusy}
              onClick={() => {
                setBioDismissed(true);
                setBioCanceled(false);
                setError("");
              }}
            >
              关闭生物认证（切换账号或使用密码）
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="w-full text-[var(--cn-text-muted)]"
              disabled={bioBusy}
              onClick={() => {
                void forgetRemoteBiometric(address, false).then(() => {
                  setBioInfo(null);
                  setBioDismissed(true);
                  setError("");
                });
              }}
            >
              移除本机生物认证绑定
            </Button>
            {address && <OfflineAccess disabled={bioBusy} onOpen={onLogin} />}
          </div>
        ) : page === "login"
          ? <>
              {bioCap?.available && bioInfo && (
                <Button
                  type="button"
                  variant="secondary"
                  className="w-full"
                  leftIcon={<Fingerprint size={16} />}
                  onClick={() => {
                    markPrompted();
                    setBioDismissed(false);
                    setError("");
                    void runBiometricLogin();
                  }}
                >
                  使用{biometricLabel(bioCap)}登录 {bioInfo.username}
                </Button>
              )}
              <SignIn key={revision} username={username.trim()} account={account} onLogin={onLogin} navigate={navigate}
                saved={saved} forget={async (keyOnly) => {
                  await forgetLogin(address, keyOnly, saved?.id);
                  setSaved(lastLogin(address));
                  if (!keyOnly) setUsername("");
                }} />
            </>
          : <Recover page={page} username={username.trim()} account={account} onLogin={onLogin}
              back={() => navigate("login")} />}
      </section>
    </main>
  );
}

function AuthenticatorCode({ autoFocus = false }: { autoFocus?: boolean }) {
  return <Input label="Authenticator 动态验证码" name="code" inputMode="numeric" autoComplete="one-time-code" autoFocus={autoFocus}
    pattern="[0-9]{6}" maxLength={6} required placeholder="输入 6 位数字" />;
}

function LoginKeyInput({ autoFocus, saved, forget }: {
  autoFocus: boolean; saved?: LastLogin; forget: () => void;
}) {
  const [replace, setReplace] = useState(false);
  const [paste, setPaste] = useState(false);
  const [fileName, setFileName] = useState("");
  if (saved && !replace) return (
    <div>
      <input type="hidden" name="useSavedKey" value="yes" />
      <div role="status" className="flex items-center gap-2 rounded-lg bg-[var(--cn-bg-elevated)] p-3 text-sm">
        <FileKey size={18} className="shrink-0 text-[var(--cn-accent)]" aria-hidden />
        <span className="break-all">已加载 <bdi>{saved.username}</bdi> 的登录密钥</span>
      </div>
      <div className="mt-1 flex justify-between">
        <Button variant="ghost" size="sm" onClick={() => setReplace(true)}>更换密钥</Button>
        <Button variant="ghost" size="sm" onClick={forget}>忘记本机密钥</Button>
      </div>
    </div>
  );
  return (
    <div>
      {paste
        ? <Input label="登录密钥" type="password" name="key" autoComplete="off" autoFocus required
            maxLength={256} spellCheck={false} placeholder="粘贴完整密钥" />
        : <label className="cn-input-field">
            <span className="cn-input-label">导入登录密钥</span>
            <input type="file" className="peer sr-only" name="key" aria-label="选择登录密钥文件"
              accept=".cnkey,application/octet-stream,text/plain" autoFocus={autoFocus} required
              onChange={(event) => setFileName(event.target.files?.[0]?.name ?? "")} />
            <span className="flex min-h-14 cursor-pointer items-center justify-center gap-2 rounded-lg border border-dashed border-[var(--cn-border-strong)] px-3 text-sm text-[var(--cn-accent)] hover:border-[var(--cn-accent)] peer-focus-visible:outline-2 peer-focus-visible:outline-[var(--cn-accent)]">
              <FileKey size={18} aria-hidden className="shrink-0" />
              <span className="truncate">{fileName || "选择 .cnkey 文件"}</span>
            </span>
          </label>}
      <button type="button" className="mt-1 min-h-8 cursor-pointer text-xs text-[var(--cn-accent)] hover:underline"
        onClick={() => { setPaste(!paste); setFileName(""); }}>
        {paste ? "改用密钥文件" : "改为粘贴密钥"}
      </button>
      {saved && <button type="button" className="ml-4 min-h-8 text-xs text-[var(--cn-accent)]"
        onClick={() => { setReplace(false); setFileName(""); }}>使用本机密钥</button>}
      {canRememberKey()
        ? <label className={hint + " flex min-h-8 items-center gap-2"}>
            <input type="checkbox" name="rememberKey" key={String(paste)} defaultChecked={!paste} />
            在本机记住密钥，公共设备请勿勾选
          </label>
        : <p className={hint}>此浏览器需要 HTTPS 和本机存储权限才能记住密钥。</p>}
    </div>
  );
}

interface FormProps {
  username: string;
  account: React.ReactNode;
  onLogin: OnLogin;
}

const choices = [
  { method: "password", name: "密码", icon: LockKeyhole },
  { method: "totp", name: "Authenticator", icon: Smartphone },
  { method: "key", name: "密钥", icon: KeyRound },
] as const;

function LoginCards({ selected, choose }: { selected: LoginMethod; choose: (method: LoginMethod) => void }) {
  return (
    <div className="cn-login-choices" role="radiogroup" aria-label="登录方式">
      {choices.map(({ method, name, icon: Icon }) => (
        <label key={method} className="relative">
          <input className="absolute inset-0 z-10 h-full w-full cursor-pointer opacity-0"
            type="radio" name="method" value={method} checked={selected === method}
            onChange={() => choose(method)} />
          <span className="cn-login-choice">
            <Icon size={21} strokeWidth={1.8} aria-hidden />
            {name}
            {selected === method && <Check className="absolute right-1.5 top-1.5" size={12} strokeWidth={3} aria-hidden />}
          </span>
        </label>
      ))}
    </div>
  );
}

function LoginInput({ method, first }: { method: Exclude<LoginMethod, "key">; first?: LoginMethod }) {
  if (method === "password") {
    return <Input label="登录密码" type="password" name="password" autoComplete="current-password"
      required autoFocus={!!first} leftIcon={<LockKeyhole size={15} />} />;
  }
  if (first === "password") {
    return <Input label="动态验证码或恢复码" name="code" autoFocus autoComplete="one-time-code"
      autoCapitalize="none" spellCheck={false} required
      hint="输入 Authenticator 的 6 位动态验证码，或使用一次性恢复码。" />;
  }
  return <AuthenticatorCode autoFocus={!!first} />;
}

// Read one credential from the active step. Never carry it into the next request.
function readProof(method: Exclude<LoginMethod, "key">, form: FormData) {
  if (method === "password") return { password: String(form.get("password") ?? "") };
  return { code: String(form.get("code") ?? "").trim() };
}

// Keep only a deadline for this tab and server. The server enforces the wait.
function usePasswordRetry() {
  const key = "cloudnotes.passwordRetry:" + (remoteAddress() ?? "web");
  const [until, setUntil] = useState(() => {
    try {
      const saved = Number(sessionStorage.getItem(key));
      if (saved > Date.now() && saved <= Date.now() + 3_600_000) return saved;
    } catch { /* Storage may be disabled. */ }
    return 0;
  });
  const [, tick] = useReducer((n: number) => n + 1, 0);
  const remaining = Math.max(0, until - Date.now());
  useEffect(() => {
    if (!remaining) return;
    const timer = window.setTimeout(tick, remaining % 1000 || 1000);
    return () => window.clearTimeout(timer);
  }, [remaining]);
  function wait(seconds: number) {
    const deadline = Date.now() + seconds * 1000;
    setUntil(deadline);
    try { sessionStorage.setItem(key, String(deadline)); } catch { /* In-memory timer still works. */ }
  }
  return { seconds: Math.ceil(remaining / 1000), wait, until };
}

function SignIn({ username, account, onLogin, navigate, saved, forget }: FormProps & {
  navigate: (page: Page) => void; saved?: LastLogin; forget: (keyOnly: boolean) => Promise<void>;
}) {
  const [method, setMethod] = useState<LoginMethod>(saved?.method ?? "password");
  const [pending, setPending] = useState<LoginChallenge & { expiresAt: number }>();
  const firstKey = useRef<string | null | undefined>(undefined);
  const [answer, setAnswer] = useState("");
  const { run, busy, notice, clearNotice } = useAction();
  const captcha = useResource<{ id: string; image: string }>("captcha");
  const needsCaptcha = !pending && method !== "key";
  const active = pending?.next_method ?? method;
  const savedKey = saved?.hasKey && (!username ||
    [saved.username, saved.identifier, saved.keyEmail].some(value => value?.toLowerCase() === username.toLowerCase())) ? saved : undefined;
  const retry = usePasswordRetry();
  const waiting = active === "password" && retry.seconds > 0;
  const restart = !!pending && active === "password" && retry.until >= pending.expiresAt;
  const submitLabel = restart ? "请返回登录" : pending ? "验证并登录" : "登录";

  useEffect(() => {
    if (!pending) return;
    const timer = window.setTimeout(() => { firstKey.current = undefined; }, pending.expiresAt - Date.now());
    return () => { window.clearTimeout(timer); firstKey.current = undefined; };
  }, [pending]);

  // Replace a two-minute captcha after a long wait without polling while idle.
  const captchaTime = useRef(0);
  useEffect(() => { captchaTime.current = Date.now(); }, [captcha.data]);
  useEffect(() => {
    if (needsCaptcha && !waiting && captcha.data && Date.now() - captchaTime.current >= 110_000) refresh();
  }, [needsCaptcha, waiting, captcha.data]);

  function refresh() {
    setAnswer("");
    captcha.setData(undefined);
    void captcha.refresh();
  }

  async function authenticate(form: FormData) {
    if (active === "key") {
      const step = pending ? { challenge: pending.challenge } : { username: "" as const };
      if (form.has("useSavedKey") && savedKey) {
        return { result: await loginWeb({ ...step, savedKey }), imported: undefined };
      }
      const key = await readLoginKey(form.get("key") ?? "");
      const result = await loginWeb({ ...step, key });
      return { result, imported: form.has("rememberKey") ? key : null };
    }
    const proof = readProof(active, form);
    if (pending) return { result: await loginWeb({ challenge: pending.challenge, ...proof }), imported: firstKey.current };
    if (!username || !captcha.data || !answer) throw new Error("请填写账号和加法验证码。");
    return { result: await loginWeb({ username, captcha_id: captcha.data.id, answer, ...proof }), imported: undefined };
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (waiting || restart) return;
    const form = new FormData(event.currentTarget);
    void run(async () => {
      try {
        const { result, imported } = await authenticate(form);
        if ("challenge" in result) {
          firstKey.current = imported;
          setAnswer("");
          setPending({ ...result, expiresAt: Date.now() + 180_000 });
        } else {
          firstKey.current = undefined;
          const stored = await rememberLogin(result, method, method === "key" ? "" : username, imported);
          if (!stored && imported) window.alert("登录成功，但无法保存本机密钥。下次登录时请重新导入。");
          onLogin(result);
        }
      } catch (error) {
        if (needsCaptcha) refresh();
        const failure = parseAppError(error);
        if (active === "password" && failure?.code === "PasswordRetryCooldown") {
          retry.wait(failure.detail.retry_after_sec);
          return;
        }
        throw error;
      }
    });
  }

  return (
    <>
    <form onSubmit={submit}>
      <fieldset disabled={busy} className="min-w-0 space-y-4">
        {pending
          ? <div className="flex items-center gap-2 border-b border-[var(--cn-border)] pb-3" role="status">
              <CircleCheck size={18} className="shrink-0 text-[var(--cn-success)]" aria-hidden />
              <span className="text-sm">第一步已通过，请完成第二步验证。</span>
            </div>
          : <LoginCards selected={method} choose={(value) => { setMethod(value); clearNotice(); }} />}
        {needsCaptcha && account}
        {active === "key"
          ? <LoginKeyInput autoFocus={!!pending} saved={savedKey} forget={() => void run(() => forget(true))} />
          : <LoginInput key={pending ? "verify" : method} method={active} first={pending ? method : undefined} />}
        {needsCaptcha && <>
          <MathChallenge image={captcha.data?.image ?? ""} answer={answer} onAnswer={setAnswer}
            onRefresh={() => { clearNotice(); refresh(); }} disabled={busy || captcha.loading} />
          {captcha.notice}
        </>}
        {notice}
        {restart
          ? <p role="alert" className={hint}>等待时间超过二次验证有效期，请返回登录并在等待结束后重新验证。</p>
          : waiting && <p role="alert" className={hint}>密码验证未通过，请检查登录信息。</p>}
        <Button type="submit" variant="primary" size="lg" className="w-full" loading={busy}
          disabled={waiting || restart || (needsCaptcha && (!username || !answer || !captcha.data))}
          rightIcon={!waiting && <ArrowRight size={16} />}>
          {waiting ? `${retry.seconds} 秒后可再次提交密码` : submitLabel}
        </Button>
        {pending
          ? <Button variant="ghost" className="w-full" onClick={() => {
              setPending(undefined);
              clearNotice();
              if (method !== "key") refresh();
            }}>返回登录</Button>
          : <div className="flex flex-wrap justify-between gap-1">
              <Button variant="ghost" onClick={() => navigate("reset")}>找回密码</Button>
              <Button variant="ghost" onClick={() => navigate("recovery")}>恢复词登录</Button>
            </div>}
        {!pending && saved && <Button variant="ghost" size="sm" className="w-full"
          onClick={() => void run(() => forget(false))}>忘记本机账号{saved.hasKey ? "和密钥" : ""}</Button>}
      </fieldset>
    </form>
    {!pending && remoteAddress() && <OfflineAccess disabled={busy} onOpen={onLogin} />}
    </>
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
          await rememberLogin(result, "password", username);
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
