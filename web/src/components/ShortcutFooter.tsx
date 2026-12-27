export function ShortcutFooter() {
  return (
    <footer
      data-testid="shortcut-footer"
      className="fixed inset-x-0 bottom-0 z-30 shrink-0 border-t border-white/60 bg-[#f6f3fa]/95 px-3 py-1.5 text-[11px] leading-[1.45] text-[rgba(28,28,40,0.68)] shadow-[0_-4px_16px_rgba(60,20,90,0.08)] backdrop-blur-xl"
    >
      <div className="flex flex-wrap gap-x-2 gap-y-0.5">
        <span>
          <kbd className="font-sans text-[#1c1c28]">Ctrl+Alt+Shift+F9</kbd> 开始/结束
        </span>
        <span className="text-[rgba(28,28,40,0.52)]">·</span>
        <span>
          <kbd className="font-sans text-[#1c1c28]">Esc Esc</kbd> 急停
        </span>
        <span className="text-[rgba(28,28,40,0.52)]">·</span>
        <span>
          <kbd className="font-sans text-[#1c1c28]">按住 F8</kbd> 说话
        </span>
      </div>
      <div className="text-[10.5px] text-[rgba(28,28,40,0.56)]">点击、滚轮或键盘输入会暂停执行；关窗口只最小化到托盘。</div>
    </footer>
  );
}