import { useRef, useState, type FormEvent, type MouseEvent } from "react";
import { Send } from "lucide-react";
import { api } from "@/lib/api";
import { cn } from "@/lib/utils";

interface CommandInputProps {
  variant?: "main" | "hud";
  className?: string;
  inputTestId?: string;
  buttonTestId?: string;
  /** 小图标气泡内输入：点中时临时激活 HUD 窗口，让键盘焦点真正落到 input 上。 */
  hudFocus?: boolean;
  onSent?: () => void;
  onError?: (message: string) => void;
}

export function CommandInput({
  variant = "main",
  className,
  inputTestId = "command-input",
  buttonTestId = "command-send",
  hudFocus = false,
  onSent,
  onError,
}: CommandInputProps) {
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const hud = variant === "hud";

  const focusHudInput = () => {
    if (!hudFocus) return;
    void api
      .hudInputFocus(true)
      .then(() => {
        inputRef.current?.focus();
      })
      .catch((e) => console.error("hud input focus failed", e));
  };

  const onInputMouseDown = (e: MouseEvent<HTMLInputElement>) => {
    if (!hudFocus) return;
    // HUD 默认 WS_EX_NOACTIVATE：先让后端临时允许激活并置前，再把焦点放回输入框。
    e.preventDefault();
    focusHudInput();
  };

  const submit = async (e?: FormEvent) => {
    e?.preventDefault();
    const words = text.trim();
    if (!words || sending) return;
    setSending(true);
    setError(null);
    try {
      await api.sendText(words);
      setText("");
      if (hudFocus) {
        // 发送后保持气泡输入焦点，方便连续打字排队；气泡也会留在展开状态显示执行进度。
        focusHudInput();
      } else {
        inputRef.current?.focus();
      }
      onSent?.();
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      setError(message);
      onError?.(message);
    } finally {
      setSending(false);
    }
  };

  return (
    <form
      data-testid={hud ? "hud-command-form" : "main-command-form"}
      onSubmit={(e) => void submit(e)}
      className={cn("flex min-w-0 items-center", hud ? "gap-1" : "gap-1.5", className)}
    >
      <input
        ref={inputRef}
        data-testid={inputTestId}
        type="text"
        value={text}
        onChange={(e) => setText(e.target.value)}
        onMouseDown={onInputMouseDown}
        placeholder="打字下指令，回车发送"
        aria-label="文字指令"
        aria-invalid={Boolean(error)}
        autoComplete="off"
        autoCorrect="off"
        spellCheck={false}
        title={error ?? "打字下指令，回车发送"}
        className={cn(
          "min-w-0 flex-1 border bg-white/80 text-[#1c1c28] outline-none transition-colors placeholder:text-[rgba(28,28,40,0.42)] focus:border-[#2563eb]/60 focus:bg-white",
          hud
            ? "h-7 rounded-lg border-[rgba(28,28,40,0.14)] px-2 text-[10.5px] leading-none"
            : "h-9 rounded-xl border-[rgba(28,28,40,0.12)] px-3 text-[12px] shadow-[inset_0_1px_2px_rgba(28,28,40,0.04)]",
          error && "border-red-400/70",
        )}
      />
      <button
        type="submit"
        data-testid={buttonTestId}
        disabled={!text.trim() || sending}
        title="发送指令"
        className={cn(
          "shrink-0 rounded-lg font-semibold transition-all disabled:cursor-not-allowed disabled:opacity-45",
          hud
            ? "inline-flex h-7 items-center gap-1 bg-[#2563eb] px-2 text-[10.5px] text-white hover:bg-[#1d4ed8]"
            : "primary-action h-9 rounded-xl px-3.5 text-[12px]",
        )}
      >
        <Send className={hud ? "size-3" : "size-3.5"} />
        发送
      </button>
    </form>
  );
}