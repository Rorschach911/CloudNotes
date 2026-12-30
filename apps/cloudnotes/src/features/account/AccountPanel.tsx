import { Tabs } from "@cloudnotes/ui";
import { useEffect, useReducer, useState } from "react";
import { Devices, Users } from "./Administration";
import { ServerBackups } from "./Backups";
import { BiometricDevices } from "./BiometricDevices";
import { HistorySettings } from "./HistorySettings";
import { LoginKey } from "./LoginKey";
import { LoginMethods } from "./LoginMethods";
import { scheduleExpiry } from "./mcpOptions";
import { Authenticator, PersonalAccount } from "./PersonalAccount";
import { PersonalMcp } from "./PersonalMcp";
import { SecurityLog } from "./SecurityAlert";
import { SecurityPolicy } from "./SecurityPolicy";
import { SmtpSettings } from "./SmtpSettings";
import { hint, usage, useWebAccount } from "./shared";

function LoginSettings() {
  const { user } = useWebAccount();
  // Refresh all credential choices together when a key expires on this page.
  const [, refresh] = useReducer((n: number) => n + 1, 0);
  useEffect(() => {
    if (user.key_expires_at != null) return scheduleExpiry(user.key_expires_at, refresh);
  }, [user.key_expires_at]);
  return (
    <>
      <LoginMethods />
      <BiometricDevices />
      <Authenticator />
      <LoginKey key={user.id} />
    </>
  );
}

export function AccountPanel() {
  const { user } = useWebAccount();
  const [tab, setTab] = useState("profile");
  return (
    <div className="space-y-4 text-left">
      <div className="flex flex-wrap items-center gap-2 text-sm">
        <strong className="break-all">{user.username}</strong>
        <span className={hint}>{user.admin ? "管理员" : "普通用户"} · {usage(user)}</span>
      </div>
      <Tabs activeKey={tab} onChange={setTab} variant="pills" className="flex-wrap"
        items={[
          { key: "profile", label: "个人账号" },
          { key: "login", label: "登录方式" },
          { key: "devices", label: "登录设备" },
          { key: "log", label: "登录日志" },
          { key: "mcp", label: "个人 MCP" },
          ...(user.admin ? [
            { key: "users", label: "用户管理" },
            { key: "policy", label: "封禁策略" },
            { key: "smtp", label: "邮件服务" },
            { key: "history", label: "版本留存" },
            { key: "backups", label: "服务器备份" },
          ] : []),
        ]} />
      {tab === "profile" && <PersonalAccount />}
      {tab === "login" && <LoginSettings />}
      {tab === "devices" && <Devices />}
      {tab === "log" && <SecurityLog />}
      {tab === "mcp" && <PersonalMcp />}
      {user.admin && tab === "users" && <Users />}
      {user.admin && tab === "policy" && <SecurityPolicy />}
      {user.admin && tab === "smtp" && <SmtpSettings />}
      {user.admin && tab === "history" && <HistorySettings />}
      {user.admin && tab === "backups" && <ServerBackups />}
    </div>
  );
}
