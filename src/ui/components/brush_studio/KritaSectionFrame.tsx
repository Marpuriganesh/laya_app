import type { FC, ReactNode } from "react";

/** Title, body and the "not painted yet" lines that belong to this section. Read-only: nothing here edits. */
export const KritaSectionFrame: FC<{ title: string; notPainted: readonly string[]; children: ReactNode }> = ({
  title,
  notPainted,
  children,
}) => (
  <section aria-label={title} className="flex flex-col gap-4 w-full max-w-full min-w-0">
    <h3 className="text-base font-bold text-zinc-900 dark:text-zinc-100">{title}</h3>
    {children}
    {notPainted.length > 0 && (
      <ul className="flex flex-col gap-1 text-[11px] text-amber-600 dark:text-amber-400 break-words">
        {notPainted.map((line) => (
          <li key={line}>
            <span className="font-semibold">not painted yet:</span> {line}
          </li>
        ))}
      </ul>
    )}
  </section>
);

/** One label/value row of a read-only section. */
export const KritaField: FC<{ label: string; value: string }> = ({ label, value }) => (
  <div className="flex justify-between items-center gap-3 text-xs min-w-0">
    <span className="text-zinc-600 dark:text-zinc-400 shrink-0">{label}</span>
    <span className="font-mono text-zinc-800 dark:text-zinc-200 text-right break-all min-w-0">{value}</span>
  </div>
);

/** Shown in place of a section's body when the preset file does not contain it. */
export const KritaAbsent: FC<{ text: string }> = ({ text }) => (
  <p className="text-xs text-zinc-500 dark:text-zinc-400 italic">{text}</p>
);
