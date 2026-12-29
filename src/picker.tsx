import { useMemo, useState } from "react";
import { ArrowLeft, Search } from "lucide-react";
import { type Account, type Found, type Quality, type Video, QUALITIES, api, bytes, time, videos } from "./lib";
import { Button, Dialog, IconButton, Notice, Thumbnail } from "./ui";

/** Choose which of the found videos to import. */
export function Picker({ found, account, queued, onImport, onBack, onPlaylists, onPlans }: {
  found: Found;
  account: Account | null;
  /** Already in the list below. */
  queued: Set<string>;
  onImport: (videos: Video[], quality: Quality) => void;
  onBack: () => void;
  onPlaylists: () => void;
  onPlans: () => void;
}) {
  const imported = useMemo(() => new Set(found.imported), [found]);
  const possible = (v: Video) => !v.blocked && !queued.has(v.id);
  const [chosen, setChosen] = useState(() => new Set(found.videos.filter((v) => possible(v) && !imported.has(v.id)).map((v) => v.id)));
  const [query, setQuery] = useState("");
  const [help, setHelp] = useState(false);
  const [quality, setQuality] = useState<Quality>(() => {
    const saved = localStorage.getItem("quality");
    return QUALITIES.find((q) => q.value === saved)?.value ?? "1080p60";
  });

  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const shown = found.videos.filter((v) => words.every((w) => v.title.toLowerCase().includes(w)));
  const selectable = shown.filter(possible);
  const all = selectable.length > 0 && selectable.every((v) => chosen.has(v.id));
  const picked = found.videos.filter((v) => chosen.has(v.id) && possible(v));

  const toggle = (ids: string[], on: boolean) => {
    const next = new Set(chosen);
    for (const id of ids) {
      if (on) next.add(id);
      else next.delete(id);
    }
    setChosen(next);
  };

  const mbit = QUALITIES.find((q) => q.value === quality)!.mbit;
  const size = picked.reduce((sum, v) => sum + ((v.duration ?? 0) * mbit * 1e6) / 8, 0);
  const free = account ? Math.max(0, account.storage_limit_bytes - account.storage_used_bytes) : null;
  const tooBig = free !== null && size > free;

  return (
    <section aria-label="Choose videos" className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center gap-2 px-6 pt-4 pb-3">
        <IconButton label="Back" onClick={onBack}><ArrowLeft className="size-5" /></IconButton>
        <div className="min-w-0">
          <h1 className="truncate text-lg font-semibold">{found.title ?? "Choose your videos"}</h1>
          <p className="text-sm text-muted">{videos(found.videos.length)} found</p>
        </div>
      </div>

      <div className="min-h-0 flex-1 space-y-3 overflow-y-auto px-6 pb-4">
        {found.playlists.length > 0 && (
          <Notice tone="info" action={<Button onClick={onPlaylists}>Show the whole playlist</Button>}>
            {found.playlists.length === 1 ? "This link is part of a playlist." : "These links are part of playlists."}
          </Notice>
        )}
        {found.problems.length > 0 && (
          <Notice>
            <p className="font-medium">{found.problems.length === 1 ? "One link didn't work" : `${found.problems.length} links didn't work`}</p>
            <ul className="mt-1 space-y-1 text-sm text-muted">
              {found.problems.map((p) => (
                <li key={p.link}><span className="selectable break-all text-text">{p.link}</span>: {p.message}</li>
              ))}
            </ul>
          </Notice>
        )}

        {found.videos.length > 1 && (
          <div className="flex items-center gap-4">
            <label className="flex h-9 items-center gap-3 pl-3 text-sm font-medium">
              <input type="checkbox" className="size-5 accent-primary" checked={all} disabled={!selectable.length} onChange={(e) => toggle(selectable.map((v) => v.id), e.target.checked)} />
              {words.length ? "Select all results" : "Select all"}
            </label>
            {found.videos.length > 12 && (
              <label className="ml-auto flex h-9 w-60 items-center gap-2 rounded-lg border border-line bg-card px-3 text-muted">
                <Search className="size-4" />
                <input type="search" aria-label="Search titles" placeholder="Search titles" value={query} onChange={(e) => setQuery(e.target.value)} className="w-full bg-transparent text-sm text-text outline-none" />
              </label>
            )}
          </div>
        )}

        <ul className="space-y-1">
          {shown.map((v) => {
            const ok = possible(v);
            const note = v.blocked ?? (queued.has(v.id) ? "Already in your list" : imported.has(v.id) ? "Imported before" : null);
            return (
              <li key={v.id} className="row">
                <label className={`flex items-center gap-4 rounded-xl p-2 pl-3 ${ok ? "hover:bg-card" : "!cursor-default"}`}>
                  <input type="checkbox" className="size-5 shrink-0 accent-primary" aria-label={v.title} disabled={!ok} checked={ok && chosen.has(v.id)} onChange={(e) => toggle([v.id], e.target.checked)} />
                  <Thumbnail id={v.id} duration={v.duration ? time(v.duration) : null} dim={!ok} />
                  <span className="min-w-0">
                    <span className={`line-clamp-2 ${ok ? "" : "text-muted"}`}>{v.title}</span>
                    {note ? <span className={`block text-sm ${v.blocked ? "text-warn" : "text-muted"}`}>{note}</span> : v.channel && <span className="block truncate text-sm text-muted">{v.channel}</span>}
                  </span>
                </label>
              </li>
            );
          })}
        </ul>
        {found.channel && !words.length && (
          <p className="py-2 text-sm text-muted">
            Unlisted and private videos aren&rsquo;t shown on a channel.{" "}
            <button type="button" className="text-primary underline" onClick={() => setHelp(true)}>How to import them</button>
          </p>
        )}
        {!shown.length && words.length > 0 && <p className="py-8 text-center text-muted">No titles match &ldquo;{query}&rdquo;.</p>}
      </div>

      {help && (
        <Dialog title="Import unlisted videos" onClose={() => setHelp(false)}>
          <p className="mt-2 text-muted">Put them in a playlist once, then paste its link here.</p>
          <ol className="mt-4 list-decimal space-y-2 pl-5">
            <li>Open YouTube Studio and go to <b>Content</b>.</li>
            <li>Filter by <b>Visibility: Unlisted</b> and tick your videos.</li>
            <li>Choose <b>Add to playlist</b> and create a new playlist. Set it to <b>Unlisted</b>.</li>
            <li>Open the playlist on YouTube, copy its link and paste it in this app.</li>
          </ol>
          <p className="mt-4 text-sm text-muted">Private videos can&rsquo;t be imported. Set them to Unlisted first.</p>
          <div className="mt-6 flex justify-end gap-2">
            <Button look="ghost" onClick={() => setHelp(false)}>Close</Button>
            <Button look="primary" autoFocus onClick={() => void api.openStudio()}>Open YouTube Studio</Button>
          </div>
        </Dialog>
      )}

      <footer className="space-y-3 border-t border-line bg-card px-6 py-4">
        {tooBig && (
          <Notice action={<Button onClick={onPlans}>Get more storage</Button>}>
            <p className="text-sm">This needs about {bytes(size)}, but you have {bytes(free)} left. The app imports as many as fit.</p>
          </Notice>
        )}
        <div className="flex flex-wrap items-center gap-4">
          <label className="min-w-0 flex-1 text-sm">
            <span className="mb-1 block text-muted">Quality</span>
            <select
              value={quality}
              onChange={(e) => { setQuality(e.target.value as Quality); localStorage.setItem("quality", e.target.value); }}
              className="h-10 w-full max-w-80 rounded-lg border border-line bg-raised px-3"
            >
              {QUALITIES.map((q) => <option key={q.value} value={q.value}>{q.name}</option>)}
            </select>
          </label>
          <div className="flex items-center gap-4">
            {size > 0 && <span className="text-sm text-muted">about {bytes(size)}</span>}
            <Button look="primary" big disabled={!picked.length} onClick={() => onImport(picked, quality)}>
              {picked.length ? `Import ${videos(picked.length)}` : "Import"}
            </Button>
          </div>
        </div>
        <p className="text-xs text-muted">If a video isn&rsquo;t available in this quality, you get the best one it has. Only import videos you own or have permission to use.</p>
      </footer>
    </section>
  );
}
