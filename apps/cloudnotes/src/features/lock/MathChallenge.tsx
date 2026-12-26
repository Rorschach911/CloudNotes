import { Input } from "@cloudnotes/ui";
import { RefreshCw } from "lucide-react";

interface MathChallengeProps {
  image: string;
  answer: string;
  onAnswer: (answer: string) => void;
  onRefresh: () => void;
  disabled?: boolean;
}

export function MathChallenge({ image, answer, onAnswer, onRefresh, disabled }: MathChallengeProps) {
  return (
    <div className="flex flex-wrap items-end gap-2">
      <Input label="加法验证码" name="answer" inputMode="numeric" pattern="[0-9]+"
        className="min-w-24 flex-1" placeholder="输入结果" value={answer} required
        autoComplete="off" maxLength={3} disabled={disabled || !image}
        onChange={(event) => onAnswer(event.target.value.replace(/\D/g, ""))} />
      <button type="button" title="换一道题" aria-label="刷新加法验证码"
        className="flex cursor-pointer items-center gap-1 rounded-lg border border-[var(--cn-border)] pr-1.5 text-xs disabled:opacity-60"
        onClick={onRefresh} disabled={disabled}>
        {image
          ? <img alt="加法算式" width="138" height="44" className="rounded-l-lg" src={image} />
          : <span className="grid h-11 w-32 place-items-center">获取验证码</span>}
        <RefreshCw size={14} />
      </button>
    </div>
  );
}
