import { StrictMode, useCallback, useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { listen } from "@tauri-apps/api/event";
import { ChevronDown, CircleHelp, Loader2 } from "lucide-react";
import { type Found, type Progress, type Snapshot, type Start, type UpdateStatus, api, bytes, message, videos } from "./lib";
import { Connect } from "./connect";
import { Help, type Topic } from "./help";
import { HoldNotice, List } from "./list";
import { Picker } from "./picker";
import { Bar, Button, Dialog, Notice } from "./ui";
import logo from "./logo.png";
import "./styles.css";

function App() {
  const [info, setInfo] = useState<Start | null>(null);
  const [state, setState] = useState<Snapshot | null>(null);
  const [update, setUpdate] = useState<UpdateStatus>({ kind: "none" });
  const [progress, setProgress] = useState<Record<string, Progress>>({});
  const [found, setFound] = useState<Found | null>(null);
  // Kept while the list of videos is open, so Back leads to the same links.
  const [draft, setDraft] = useState("");
  const [closing, setClosing] = useState(false);
  const [help, setHelp] = useState<Topic | null>(null);

  useEffect(() => {
    let asking = false;
    let again = false;
    // Changes come in bursts: one request at a time, and one after the last.
    const refresh = async () => {
      if (asking) {
        again = true;
        return;
      }
      asking = true;
      do {
        again = false;
        const next = await api.state();
        setState(next);
        // Drop the numbers of a finished step, the next one starts at 0.
        setProgress((old) => Object.fromEntries(Object.entries(old).filter(([id]) => next.items.some((i) => i.id === id && (i.status === "downloading" || i.status === "uploading")))));
      } while (again);
      asking = false;
    };
    const stop = [
      listen("changed", () => void refresh()),
      listen<Progress>("progress", ({ payload }) => setProgress((old) => ({ ...old, [payload.id]: payload }))),
      listen<UpdateStatus>("update", ({ payload }) => setUpdate(payload)),
      listen<string>("downloader", ({ payload }) => setInfo((old) => old && { ...old, downloader_version: payload })),
      listen("close-requested", () => setClosing(true)),
    ];
    void api.start().then((s) => {
      setInfo(s);
      setState((old) => old ?? s.state);
      setUpdate(s.update);
    });
    return () => stop.forEach((s) => void s.then((f) => f()));
  }, []);

  if (!info || !state) return null;
  if (update.kind === "installing") {
    return (
      <main className="mx-auto flex h-full max-w-sm flex-col items-center justify-center gap-5 p-8 text-center">
        <img src={logo} alt="" className="size-16" />
        <h1 className="text-xl font-semibold" role="status">Updating AlwaysOn Importer</h1>
        <div className="w-full"><Bar label="Update" value={update.percent / 100} /></div>
        <p className="text-sm text-muted">The app restarts by itself in a moment.</p>
      </main>
    );
  }

  return (
    <>
      {!state.signed_in ? <Connect /> : (
        <div className="flex h-full flex-col">
          <Header info={info} state={state} onHelp={() => setHelp("paste")} />
          {found ? (
            <Picker
              // A new search starts with a new selection.
              key={found.videos.map((v) => v.id).join()}
              found={found}
              account={state.account}
              queued={new Set(state.items.filter((i) => i.status !== "done" && i.status !== "failed").map((i) => i.id))}
              onBack={() => setFound(null)}
              onPlans={() => void api.openSite("plans")}
              onPlaylists={() => void api.lookUp("", found.playlists).then(setFound)}
              onImport={(picked, quality) => { void api.add(picked, quality); setFound(null); setDraft(""); }}
            />
          ) : (
            <main className="min-h-0 flex-1 space-y-6 overflow-y-auto px-6 py-6">
              {update.kind === "ready" && (
                <Notice tone="info" action={<Button look="primary" onClick={() => void api.installUpdate()}>Restart now</Button>}>A new version is ready. Your imports continue after the restart.</Notice>
              )}
              {state.hold && <HoldNotice hold={state.hold} />}
              <Paste text={draft} setText={setDraft} onFound={setFound} onUnlisted={() => setHelp("unlisted")} compact={state.items.length > 0} />
              {state.items.length > 0 && <List state={state} progress={progress} />}
            </main>
          )}
        </div>
      )}
      {help && <Help topic={help} onClose={() => setHelp(null)} />}
      {closing && (
        <Dialog title="Your videos are still importing" onClose={() => setClosing(false)}>
          <p className="mt-2 text-muted">You can close this window and let it finish in the background. If you quit, it continues the next time you open the app.</p>
          <div className="mt-6 flex flex-wrap justify-end gap-2">
            <Button look="ghost" onClick={() => void api.quit()}>Quit</Button>
            <Button look="primary" autoFocus onClick={() => { setClosing(false); void api.hide(); }}>Keep importing in background</Button>
          </div>
        </Dialog>
      )}
    </>
  );
}

function Paste({ text, setText, onFound, onUnlisted, compact }: { text: string; setText: (text: string) => void; onFound: (found: Found) => void; onUnlisted: () => void; compact: boolean }) {
  const [count, setCount] = useState({ videos: 0, lists: 0 });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const search = useRef(0);

  useEffect(() => {
    let current = true;
    void api.countLinks(text).then((c) => current && setCount(c));
    return () => {
      current = false;
    };
  }, [text]);

  const look = useCallback(async (value: string) => {
    if (!value.trim()) return;
    const mine = ++search.current;
    setError("");
    setBusy(true);
    try {
      const found = await api.lookUp(value);
      if (mine !== search.current) return; // cancelled
      if (found.videos.length) return onFound(found);
      setError(found.problems.length ? found.problems.map((p) => p.message).filter((m, i, all) => all.indexOf(m) === i).join(" ") : "There's no YouTube link in this text. Copy the link from your browser's address bar.");
    } catch (e) {
      if (mine === search.current) setError(message(e));
    }
    setBusy(false);
  }, [onFound]);

  /** Video links collect in the box. A playlist or channel opens right away. */
  const pasted = async (value: string) => {
    const { videos, lists } = await api.countLinks(value);
    // Text without anything to import gets its explanation right away.
    if (lists || !videos) void look(value);
  };

  const lines = text.split("\n").length;
  return (
    <section aria-label="Add videos" className="space-y-3">
      <h1 className={compact ? "text-lg font-semibold" : "text-2xl font-semibold"}>{compact ? "Add more videos" : "What do you want to import?"}</h1>
      <div className="rounded-xl border-2 border-dashed border-line bg-card p-1 transition focus-within:border-primary">
        <textarea
          autoFocus
          aria-label="YouTube links"
          rows={Math.max(compact ? 2 : 6, Math.min(lines, 10))}
          value={text}
          readOnly={busy}
          spellCheck={false}
          placeholder={compact ? "Paste more YouTube links here" : "Paste your YouTube links here\n\nA playlist, a channel, or as many videos as you like"}
          onChange={(e) => {
            const { value } = e.target;
            const kind = (e.nativeEvent as InputEvent).inputType;
            const paste = kind === "insertFromPaste" || kind === "insertFromDrop";
            // The next link goes on a line of its own.
            setText(paste && value.trim() && !value.endsWith("\n") ? `${value}\n` : value);
            setError("");
            if (paste) void pasted(value);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
              e.preventDefault();
              void look(text);
            }
          }}
          className="block w-full resize-none bg-transparent p-4 outline-none placeholder:text-muted"
        />
      </div>
      {error && <Notice tone="bad"><p>{error}</p></Notice>}
      <div className="flex items-center gap-3">
        {busy ? (
          <>
            <Loader2 className="size-5 animate-spin text-primary" />
            <span role="status">Looking for your videos…</span>
            <Button look="ghost" onClick={() => { search.current++; setBusy(false); }}>Cancel</Button>
          </>
        ) : (
          <>
            <Button look="primary" disabled={!text.trim()} onClick={() => void look(text)}>
              {count.videos && !count.lists ? `Continue with ${videos(count.videos)}` : "Find videos"}
            </Button>
            {count.videos > 0 && !count.lists && <span className="text-sm text-muted">You can paste more links first.</span>}
          </>
        )}
      </div>
      <p className="text-sm text-muted">
        Unlisted videos? YouTube hides them on a channel, so put them in a playlist first.{" "}
        <button type="button" className="text-primary underline" onClick={onUnlisted}>Show me how</button>
      </p>
    </section>
  );
}

function Header({ info, state, onHelp }: { info: Start; state: Snapshot; onHelp: () => void }) {
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const { account } = state;

  useEffect(() => {
    if (!open) return;
    const close = (e: Event) => {
      if (e instanceof KeyboardEvent ? e.key === "Escape" : !box.current?.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("pointerdown", close);
    window.addEventListener("keydown", close);
    return () => {
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("keydown", close);
    };
  }, [open]);

  const used = account && account.storage_limit_bytes ? account.storage_used_bytes / account.storage_limit_bytes : 0;
  return (
    <header className="flex h-14 shrink-0 items-center justify-between border-b border-line bg-card px-6">
      <div className="flex items-center gap-2 font-semibold"><img src={logo} alt="" className="size-7" draggable={false} />AlwaysOn Importer</div>
      <div className="flex items-center gap-1">
      <button type="button" onClick={onHelp} className="flex h-9 items-center gap-2 rounded-lg px-3 text-sm hover:bg-raised">
        <CircleHelp className="size-4 text-muted" />Help
      </button>
      <div ref={box} className="relative">
        <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className="flex h-9 items-center gap-2 rounded-lg px-3 text-sm hover:bg-raised">
          {account?.username || "Account"}<ChevronDown className="size-4 text-muted" />
        </button>
        {open && (
          <div className="absolute right-0 z-10 mt-1 w-72 space-y-4 rounded-xl border border-line bg-card p-4 shadow-xl">
            {account && (
              <div className="space-y-2">
                <p className="text-sm">{bytes(account.storage_used_bytes)} of {bytes(account.storage_limit_bytes)} used</p>
                <Bar label="Storage" value={used} tone={used > 0.9 ? "bg-warn" : "bg-primary"} />
              </div>
            )}
            <div className="grid gap-1">
              <Button className="w-full" onClick={() => void api.openSite("dashboard")}>Open my library</Button>
              <Button look="ghost" className="w-full" onClick={() => void api.disconnect()}>Disconnect this app</Button>
            </div>
            <p className="selectable text-xs text-muted">Version {info.app_version}, downloader {info.downloader_version || "missing"}</p>
          </div>
        )}
      </div>
      </div>
    </header>
  );
}

createRoot(document.getElementById("root")!).render(<StrictMode><App /></StrictMode>);
