import { useEffect, useState } from "react";
import { Check, Pause, Play, RotateCw, X } from "lucide-react";
import { type Hold, type Item, type Progress, type Snapshot, api, bytes, time, videos } from "./lib";
import { Bar, Button, IconButton, Notice, Thumbnail } from "./ui";

// What is happening now comes first, what is finished last.
const ORDER = { uploading: 0, downloading: 1, failed: 2, ready: 3, waiting: 4, done: 5 };

/** Everything that is being imported, was, or could not be. */
export function List({ state, progress }: { state: Snapshot; progress: Record<string, Progress> }) {
  const { items, paused } = state;
  const done = items.filter((i) => i.status === "done").length;
  const failed = items.filter((i) => i.status === "failed").length;
  const open = items.length - done - failed;

  const title = open
    ? `${paused ? "Paused" : state.hold ? "Waiting" : "Importing"}, ${videos(open)} left`
    : failed ? `${videos(failed)} couldn't be imported` : `All done, ${videos(done)} imported`;

  return (
    <section aria-label="Imports" className="space-y-3">
      <div className="flex flex-wrap items-center gap-2">
        <h2 className="mr-auto text-lg font-semibold" role="status">{title}</h2>
        {failed > 1 && <Button onClick={() => void api.retry()}><RotateCw className="size-4" />Try all again</Button>}
        {done > 0 && <Button look="ghost" onClick={() => void api.clearFinished()}>Clear finished</Button>}
        {done > 0 && !open && <Button look="primary" onClick={() => void api.openSite("dashboard")}>Open my library</Button>}
        {open > 0 && (paused
          ? <Button look="primary" onClick={() => void api.resume()}><Play className="size-4" />Continue</Button>
          : <Button onClick={() => void api.pause()}><Pause className="size-4" />Pause</Button>)}
      </div>
      {open > 0 && items.length > 1 && <Bar label="All videos" value={(done + failed) / items.length} tone="bg-good" />}
      <ul className="space-y-1">
        {items.toSorted((a, b) => ORDER[a.status] - ORDER[b.status]).map((item) => <Row key={item.id} item={item} progress={progress[item.id]} paused={paused || !!state.hold} />)}
      </ul>
    </section>
  );
}

function Row({ item, progress, paused }: { item: Item; progress?: Progress; paused: boolean }) {
  const [details, setDetails] = useState(false);
  const [copied, setCopied] = useState(false);
  const active = item.status === "downloading" || item.status === "uploading";
  const part = active && progress?.total ? progress.done / progress.total : null;
  const percent = part === null ? "" : ` ${Math.floor(part * 100)}%`;

  const text = {
    waiting: "Waiting",
    downloading: part === null ? "Getting the video from YouTube…" : `Downloading${percent}`,
    ready: "Downloaded, waiting to upload",
    uploading: part === null ? "Uploading to AlwaysOn…" : part >= 1 ? "Finishing up…" : `Uploading to AlwaysOn${percent}`,
    done: "In your library",
    failed: item.error?.message ?? "Couldn't be imported",
  }[item.status];
  const extra = [
    active && progress?.speed && part !== null && part < 1 ? `${bytes(progress.speed)}/s` : "",
    item.label,
    item.size ? bytes(item.size) : "",
  ].filter(Boolean).join(" · ");

  const copy = async () => {
    await navigator.clipboard.writeText(`youtu.be/${item.id}\n${item.error?.detail ?? ""}`);
    setCopied(true);
  };

  return (
    <li className="row rounded-xl bg-card p-3">
      <div className="flex items-center gap-4">
        <Thumbnail id={item.id} duration={item.duration ? time(item.duration) : null} dim={item.status === "waiting"} />
        <div className="min-w-0 flex-1">
          <p className="truncate" title={item.title}>{item.title}</p>
          <p className={`flex items-center gap-1.5 text-sm ${item.status === "failed" ? "text-bad" : item.status === "done" ? "text-good" : "text-muted"}`}>
            {item.status === "done" && <Check className="size-4" />}
            <span>{text}</span>
            {extra && <span className="ml-auto pl-3 whitespace-nowrap text-muted tabular-nums">{extra}</span>}
          </p>
          {active && !paused && (
            <div className="mt-1.5">
              <Bar key={item.status} label={item.title} value={part} tone={item.status === "uploading" ? "bg-good" : "bg-primary"} />
            </div>
          )}
        </div>
        {item.status === "failed" && <IconButton label="Try again" onClick={() => void api.retry(item.id)}><RotateCw className="size-4" /></IconButton>}
        <IconButton label={item.status === "done" || item.status === "failed" ? "Remove from list" : "Cancel this video"} onClick={() => void api.remove(item.id)}><X className="size-4" /></IconButton>
      </div>
      {item.status === "failed" && item.error?.detail && (
        <div className="mt-2 pl-28 text-sm">
          <button type="button" className="text-muted underline-offset-4 hover:underline" onClick={() => setDetails(!details)}>{details ? "Hide details" : "Details for support"}</button>
          {details && (
            <div className="mt-2 space-y-2">
              <pre className="selectable max-h-32 overflow-auto rounded-lg bg-background p-3 text-xs break-words whitespace-pre-wrap text-muted">{item.error.detail}</pre>
              <Button onClick={() => void copy()}>{copied ? "Copied" : "Copy"}</Button>
            </div>
          )}
        </div>
      )}
    </li>
  );
}

/** Why it stopped, and the one thing that helps. */
export function HoldNotice({ hold }: { hold: Hold }) {
  const again = <Button onClick={() => void api.resume()}>Try again</Button>;
  switch (hold.kind) {
    case "slow_down":
      return <Notice action={again}>YouTube asked us to slow down. Downloads continue by themselves in <Countdown until={hold.until} />.</Notice>;
    case "offline":
      return <Notice>No connection. The import continues by itself when you&rsquo;re back online.</Notice>;
    case "disk_full":
      return <Notice tone="bad" action={again}>Your computer is almost full. Free up about {bytes(hold.need)} to continue.</Notice>;
    case "storage_full":
      return (
        <Notice tone="bad" action={<><Button look="primary" onClick={() => void api.openSite("plans")}>Get more storage</Button>{again}</>}>
          The next video doesn&rsquo;t fit in your AlwaysOn storage. Delete some media or get more storage, and the import continues.
        </Notice>
      );
    case "plan_needed":
      return <Notice tone="bad" action={<><Button look="primary" onClick={() => void api.openSite("plans")}>See plans</Button>{again}</>}>Importing needs an active AlwaysOn plan.</Notice>;
    case "signed_out":
      return <Notice tone="bad" action={<Button look="primary" onClick={() => void api.disconnect()}>Connect again</Button>}>This app is no longer connected to your AlwaysOn account. Your list is kept.</Notice>;
  }
}

function Countdown({ until }: { until: number }) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  return <span className="tabular-nums">{time(Math.max(0, until - now) / 1000)}</span>;
}
