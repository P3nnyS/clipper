import { cn } from "../../lib/utils";

type StatusTone = "rec" | "amber" | "ok" | "neutral";

interface StatusBadgeProps {
  tone: StatusTone;
  label: string;
  pulse?: boolean;
  className?: string;
}

const TONE_CLASSES: Record<StatusTone, { wrap: string; dot: string }> = {
  rec: {
    wrap: "bg-rec-soft text-[#ff8a96] border-[#ff4557]/30",
    dot: "bg-rec",
  },
  amber: {
    wrap: "bg-accent-soft text-[#ffd073] border-accent/30",
    dot: "bg-accent",
  },
  ok: {
    wrap: "bg-ok-soft text-[#6ee7a0] border-ok/30",
    dot: "bg-ok",
  },
  neutral: {
    wrap: "bg-elevated text-ink-muted border-line-strong",
    dot: "bg-ink-subtle",
  },
};

export function StatusBadge({ tone, label, pulse = false, className }: StatusBadgeProps) {
  const styles = TONE_CLASSES[tone];
  return (
    <span
      className={cn(
        "inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[11px] font-medium tracking-wide whitespace-nowrap",
        styles.wrap,
        className,
      )}
    >
      <span
        className={cn(
          "h-1.5 w-1.5 rounded-full shrink-0",
          styles.dot,
          pulse && tone === "rec" && "shadow-[0_0_5px_rgba(255,69,87,0.6)]",
        )}
      />
      {label}
    </span>
  );
}
