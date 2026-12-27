import { Input } from "@cloudnotes/ui";
import { validPin } from "@/lib/password";

export function PinField({ name, label, autoFocus }: { name: string; label: string; autoFocus?: boolean }) {
  return <Input label={label} name={name} type="password" inputMode="numeric" autoComplete="off"
    pattern="[0-9]{6}" minLength={6} maxLength={6} placeholder="输入 6 位数字" autoFocus={autoFocus} required />;
}

export function NewPinFields({ initial = false }: { initial?: boolean }) {
  return (
    <>
      <PinField name="pin" label={initial ? "设置 PIN" : "新 PIN"} />
      <PinField name="confirm_pin" label={initial ? "确认 PIN" : "确认新 PIN"} />
    </>
  );
}

export function readNewPin(data: FormData) {
  const pin = String(data.get("pin") ?? "");
  if (!validPin(pin)) throw new Error("PIN 必须为 6 位数字。");
  if (pin !== data.get("confirm_pin")) throw new Error("两次输入的 PIN 不一致。");
  return pin;
}
