import { Minus, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { api } from "@/lib/api";

export function TitleBar({ version }: { version?: string }) {
  const startDrag = (e: React.MouseEvent<HTMLElement>) => {
    if (e.button !== 0) return;
    if ((e.target as HTMLElement).closest("button")) return;
    void api.windowAction("drag").catch(() => {});
  };

  return (
    <header
      data-testid="titlebar"
      onMouseDown={startDrag}
      className="flex h-10 shrink-0 items-center justify-between gap-2 border-b border-white/55 bg-white/25 px-3 select-none"
    >
      <div
        className="flex min-w-0 items-center gap-2.5"
        title={`关于 TourPaw${version ? ` v${version}` : ""} · 非官方 fork，基于 Lenfaa/sayhand（MIT）`}
      >
        <span className="grid size-6 shrink-0 place-items-center rounded-full border border-white/65 bg-[#0a7d4f] text-[11px] font-semibold text-white shadow-[inset_0_1px_0_rgba(255,255,255,0.3)]">
          T
        </span>
        <span className="shrink-0 text-[13px] leading-none font-semibold tracking-wide whitespace-nowrap text-[#1c1c28]">TourPaw</span>
        {version && <span className="shrink-0 text-[11px] leading-none whitespace-nowrap text-[rgba(28,28,40,0.56)]">v{version}</span>}
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        <Button
          variant="ghost"
          size="icon-xs"
          className="size-7 border border-[rgba(28,28,40,0.12)] bg-white/80 text-[#2a2a38] shadow-none hover:bg-white hover:text-[#1c1c28] [&_svg]:size-3.5"
          title="最小化"
          aria-label="最小化"
          onClick={() => void api.windowAction("minimize").catch(() => {})}
        >
          <Minus />
        </Button>
        <Button
          variant="ghost"
          size="icon-xs"
          className="size-7 border border-[rgba(28,28,40,0.12)] bg-white/80 text-[#2a2a38] shadow-none hover:bg-red-50 hover:text-red-700 [&_svg]:size-3.5"
          title="关闭窗口（最小化到托盘，后台继续待命）"
          aria-label="关闭窗口"
          onClick={() => void api.windowAction("hide").catch(() => {})}
        >
          <X />
        </Button>
      </div>
    </header>
  );
}