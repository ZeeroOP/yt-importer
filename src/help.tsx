import { type ReactNode } from "react";
import { api } from "./lib";
import { Button, Dialog } from "./ui";

export type Topic = "paste" | "unlisted";

const link = "text-primary underline";

const topics: { id: string; title: string; text: ReactNode }[] = [
  {
    id: "paste",
    title: "What can I paste?",
    text: (
      <ul className="list-disc space-y-1 pl-5">
        <li><b>Video links</b>, as many as you like</li>
        <li><b>A playlist</b>, to choose from all its videos</li>
        <li><b>A channel</b>, to choose from its public videos</li>
      </ul>
    ),
  },
  {
    id: "unlisted",
    title: "Why don\u2019t I see my unlisted videos?",
    text: (
      <>
        <p>YouTube only shows public videos on a channel. Put the others in a playlist, and this app finds them:</p>
        <ol className="mt-3 list-decimal space-y-2 pl-5">
          <li><button type="button" className={link} onClick={() => void api.openStudio()}>Open YouTube Studio</button> and go to <b>Content</b>.</li>
          <li>Filter by <b>Visibility: Unlisted</b> and tick your videos.</li>
          <li>Choose <b>Add to playlist</b> and create a new playlist. Set it to <b>Unlisted</b>.</li>
          <li>Open the playlist on YouTube, copy its link and paste it in this app.</li>
        </ol>
        <p className="mt-3">Only a few videos? You can also paste their links one by one.</p>
      </>
    ),
  },
  {
    id: "private",
    title: "Can I import private videos?",
    text: <p>Set them to <b>Unlisted</b> in <button type="button" className={link} onClick={() => void api.openStudio()}>YouTube Studio</button> first. Once they&rsquo;re in your library, you can set them back to Private.</p>,
  },
  {
    id: "quality",
    title: "Which quality do I get?",
    text: <p>Up to 1080p at 60 fps, or the best the video has. You can choose a smaller size before you import, to save storage.</p>,
  },
  {
    id: "close",
    title: "Can I close the app while it imports?",
    text: <p>Yes. Close the window and choose <b>Keep importing in background</b>. If you quit or restart your computer, the import continues the next time you open the app.</p>,
  },
  {
    id: "slow",
    title: "Why does YouTube ask to slow down?",
    text: <p>That happens after many downloads in a short time. Leave the app open. It waits and then continues by itself.</p>,
  },
];

export function Help({ topic, onClose }: { topic: Topic; onClose: () => void }) {
  return (
    <Dialog title="Help" onClose={onClose}>
      <div className="mt-3 divide-y divide-line">
        {topics.map((t) => (
          // The same name closes the others.
          <details key={t.id} name="help" open={t.id === topic} className="py-3">
            <summary className="cursor-pointer font-medium">{t.title}</summary>
            <div className="pt-2 text-sm text-muted">{t.text}</div>
          </details>
        ))}
      </div>
      <div className="mt-4 flex flex-wrap justify-end gap-2">
        <Button look="ghost" onClick={() => void api.openSite("contact")}>Contact support</Button>
        <Button look="primary" autoFocus onClick={onClose}>Close</Button>
      </div>
    </Dialog>
  );
}
