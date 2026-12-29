import { useState } from "react";
import { api, message } from "./lib";
import { Button, Notice } from "./ui";
import logo from "./logo.png";

/** The first thing a new customer sees: one button. */
export function Connect() {
  const [waiting, setWaiting] = useState(false);
  const [error, setError] = useState("");
  const [manual, setManual] = useState(false);
  const [key, setKey] = useState("");
  const [checking, setChecking] = useState(false);

  const connect = async () => {
    setError("");
    setWaiting(true);
    try {
      await api.connect();
    } catch (e) {
      setError(message(e));
    }
    setWaiting(false);
  };

  const useKey = async () => {
    setError("");
    setChecking(true);
    try {
      await api.connectWithKey(key);
    } catch (e) {
      setError(message(e));
      setChecking(false);
    }
  };

  return (
    <main className="mx-auto flex h-full max-w-md flex-col items-center justify-center gap-6 p-8 text-center">
      <img src={logo} alt="" className="size-20" draggable={false} />
      <div className="space-y-2">
        <h1 className="text-2xl font-semibold">Bring your YouTube videos to AlwaysOn</h1>
        <p className="text-muted">Paste a playlist or some links, and the videos appear in your AlwaysOn library.</p>
      </div>

      {error && <Notice tone="bad"><p className="text-left text-sm">{error}</p></Notice>}

      {waiting ? (
        <div className="space-y-4">
          <p className="text-lg font-medium" role="status">Click <b>Connect</b> in your browser</p>
          <p className="text-sm text-muted">This window continues by itself.</p>
          <div className="flex justify-center gap-2">
            <Button onClick={connect}>Open the page again</Button>
            <Button look="ghost" onClick={() => void api.cancelConnect()}>Cancel</Button>
          </div>
        </div>
      ) : manual ? (
        <form className="w-full space-y-3 text-left" onSubmit={(e) => { e.preventDefault(); void useKey(); }}>
          <ol className="list-decimal space-y-1 pl-5 text-sm text-muted">
            <li>
              <button type="button" className="text-primary underline" onClick={() => void api.openSite("settings/api-keys")}>Open your API keys</button> on AlwaysOn
            </li>
            <li>Create a key named &ldquo;Importer&rdquo; and copy it</li>
            <li>Paste it here</li>
          </ol>
          <input autoFocus type="password" aria-label="API key" value={key} onChange={(e) => setKey(e.target.value)} className="h-11 w-full rounded-lg border border-line bg-card px-3" />
          <div className="flex gap-2">
            <Button type="submit" look="primary" busy={checking} disabled={!key.trim()}>Connect</Button>
            <Button look="ghost" onClick={() => { setManual(false); setError(""); }}>Back</Button>
          </div>
        </form>
      ) : (
        <>
          <Button look="primary" big autoFocus onClick={connect}>Connect to AlwaysOn</Button>
          <button type="button" className="text-sm text-muted underline-offset-4 hover:underline" onClick={() => setManual(true)}>Having trouble? Connect with a key</button>
        </>
      )}
    </main>
  );
}
