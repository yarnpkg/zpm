export function KeywordsCard({keywords}: {keywords: Array<string>}) {
  // Some packages repeat theirs, or leave empty ones.
  const unique = [...new Set(keywords.filter(keyword => typeof keyword === `string` && keyword.trim()))];
  if (unique.length === 0) return null;

  return (
    <div className={`border border-[var(--line)] rounded-xl bg-[var(--card)] backdrop-blur-lg p-4`}>
      <div className={`flex items-center justify-between mb-3`}>
        <span className={`mono text-[10.5px] tracking-[0.12em] text-[var(--fg-mute)] uppercase`}>Keywords</span>
        <span className={`text-[11.5px] text-[var(--fg-mute)]`}>{unique.length}</span>
      </div>
      <div className={`flex flex-wrap gap-1.5`}>
        {unique.map(kw => (
          <a
            key={kw}
            href={`https://www.npmjs.com/search?q=${encodeURIComponent(`keywords:${kw}`)}`}
            target={`_blank`}
            rel={`noopener noreferrer`}
            title={`Other packages with this keyword, on npmjs.com`}
            className={`mono text-[11px] py-1 px-2.5 rounded-full border border-[var(--line)] text-[var(--fg-dim)] no-underline transition-all hover:border-[var(--accent-line)] hover:text-[var(--accent)] hover:bg-[var(--accent-soft)]`}
          >
            {kw}
          </a>
        ))}
      </div>
    </div>
  );
}
