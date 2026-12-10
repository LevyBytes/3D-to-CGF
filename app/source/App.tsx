import { useCallback, useEffect, useRef, useState } from "react";
import {
  convert,
  inApp,
  isBlend,
  listCollections,
  MODELS,
  pickFile,
  pickFolder,
  readProgress,
  SOURCES,
  type Collection,
  type ModelRef,
} from "./commands";
import { CompareView, type Side, type SideInfo } from "./compare-view";
import { needs } from "./needs";
import { ToolsSheet } from "./tools-sheet";

interface Panel {
  model: ModelRef | null;
  info: SideInfo | null;
  error: string | null;
}

const EMPTY: Panel = { model: null, info: null, error: null };

/** What the convert form holds. */
interface Form {
  input: string;
  collections: Collection[];
  collection: string;
  folder: string;
  skeleton: string;
  bones: string;
  textureFolder: string;
  height: string;
}

const BLANK: Form = { input: "", collections: [], collection: "", folder: "", skeleton: "", bones: "", textureFolder: "", height: "" };

/** A .blend file being opened on one side: its collections, to choose the one to show. */
interface Opening {
  side: Side;
  path: string;
  collections: Collection[];
  collection: string;
}

function fileName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

/** A side's line under its title; while it loads, what the program is doing now. Only a
 * .blend collection's side is given that line: the program's other reads do not set it. */
function describe(panel: Panel, progress: string): string {
  if (panel.error) return panel.error;
  if (!panel.info) return progress ? `Loading… ${progress}` : "Loading…";
  const { vertices, triangles, bones, clips } = panel.info;
  const parts = [`${vertices.toLocaleString()} vertices`, `${Math.round(triangles).toLocaleString()} triangles`];
  if (bones > 0) parts.push(`${bones} bones`);
  if (clips.length > 0) parts.push(`${clips.length} animation${clips.length === 1 ? "" : "s"}`);
  return parts.join(", ");
}

/** A side given a model, kept as it is when that model is the one it shows already: the view
 * loads a side only when its file, collection or animation changes, so a cleared side would
 * wait for a load that never comes. */
function showing(panel: Panel, model: ModelRef): Panel {
  const now = panel.model;
  if (
    now !== null &&
    now.path === model.path &&
    now.collection === model.collection &&
    now.animation === model.animation &&
    now.written === model.written
  )
    return panel;
  return { ...EMPTY, model };
}

function title(model: ModelRef): string {
  return model.collection ? `${model.collection} (${fileName(model.path)})` : fileName(model.path);
}

/** The seconds a run has taken so far, counted while it runs, so a long wait shows it is still going. */
function Elapsed({ since }: { since: number }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  const seconds = Math.max(0, Math.floor((now - since) / 1000));
  const text = seconds < 60 ? `${seconds} s` : `${Math.floor(seconds / 60)} min ${String(seconds % 60).padStart(2, "0")} s`;
  return (
    <span className="elapsed" aria-label={`Running for ${text}`}>
      {text}
    </span>
  );
}

export function App() {
  const [left, setLeft] = useState<Panel>(EMPTY);
  const [right, setRight] = useState<Panel>(EMPTY);
  const [status, setStatus] = useState<{ text: string; error: boolean }>({ text: "", error: false });
  const [busy, setBusyFlag] = useState(false);
  const [busySince, setBusySince] = useState<number | null>(null);
  const setBusy = useCallback((running: boolean) => {
    setBusyFlag(running);
    setBusySince(running ? Date.now() : null);
  }, []);
  const [form, setForm] = useState<Form | null>(null);
  const [warnings, setWarnings] = useState<string[] | null>(null);
  const [clip, setClip] = useState(0);
  const [turns, setTurns] = useState(0);
  const [toolsOpen, setToolsOpen] = useState(false);
  const [opening, setOpening] = useState<Opening | null>(null);
  // The forms hang below the bar, which takes a second line when its buttons do not fit.
  const barRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const bar = barRef.current;
    if (!bar) return;
    const measure = () => document.documentElement.style.setProperty("--bar-height", `${bar.offsetHeight}px`);
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(bar);
    return () => watch.disconnect();
  }, []);

  // Escape closes what hangs below the bar, the top one first, unless a run is going.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || busy) return;
      if (opening) setOpening(null);
      else if (form) setForm(null);
      else if (toolsOpen) setToolsOpen(false);
      else if (warnings) setWarnings(null);
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, opening, form, toolsOpen, warnings]);

  // In a plain browser the two models come from the page address, for automated screenshots.
  useEffect(() => {
    if (inApp) return;
    const query = new URLSearchParams(window.location.search);
    const l = query.get("left");
    const r = query.get("right");
    if (l) setLeft({ ...EMPTY, model: { path: l } });
    if (r) setRight({ ...EMPTY, model: { path: r } });
    setTurns(Number(query.get("turns") ?? 0) || 0);
  }, []);

  // While a run goes or a side loads, what the program is doing now, asked twice a second.
  const [progress, setProgress] = useState("");
  const loading = [left, right].some((panel) => panel.model && !panel.info && !panel.error);
  useEffect(() => {
    if (!busy && !loading) {
      setProgress("");
      return;
    }
    let current = true;
    const ask = () =>
      readProgress()
        .then((line) => current && setProgress(line))
        .catch(() => {});
    ask();
    const timer = setInterval(ask, 500);
    return () => {
      current = false;
      clearInterval(timer);
    };
  }, [busy, loading]);

  const onLoaded = useCallback((side: Side, info: SideInfo | null, error: string | null) => {
    const set = side === "left" ? setLeft : setRight;
    set((panel) => ({ ...panel, info, error }));
  }, []);

  const fail = (error: unknown) => setStatus({ text: String(error), error: true });

  const openSide = async (side: Side) => {
    const path = await pickFile(side === "left" ? "Open the source model" : "Open the converted model", "3D models", MODELS);
    if (!path) return;
    if (isBlend(path)) {
      // A .blend file holds many models: read its collections, then show the one chosen.
      setForm(null);
      setToolsOpen(false);
      setOpening({ side, path, collections: [], collection: "" });
      setBusy(true);
      setStatus({ text: `Reading the collections of ${fileName(path)}…`, error: false });
      try {
        const collections = await listCollections(path);
        if (collections.length === 0) throw new Error(`${fileName(path)} has no collection that holds objects`);
        setOpening((o) => (o && o.path === path ? { ...o, collections, collection: collections[0].name } : o));
        setStatus({ text: "", error: false });
      } catch (error) {
        setOpening(null);
        fail(error);
      } finally {
        setBusy(false);
      }
      return;
    }
    (side === "left" ? setLeft : setRight)((panel) => showing(panel, { path, animation: panel.model?.animation }));
  };

  const openCollection = () => {
    if (!opening?.collection) return;
    const { side, path, collection } = opening;
    (side === "left" ? setLeft : setRight)((panel) => showing(panel, { path, collection, animation: panel.model?.animation }));
    setOpening(null);
  };

  // One animation database plays on both sides, so their loops can be compared.
  const openAnimation = async () => {
    const animation = await pickFile("Open an animation database", "Animation databases", ["dba"]);
    if (!animation) return;
    setClip(0);
    for (const set of [setLeft, setRight]) {
      set((panel) => (panel.model ? showing(panel, { ...panel.model, animation }) : panel));
    }
  };

  const chooseInput = async () => {
    const input = await pickFile("Choose the file to convert", "Wavefront OBJ, binary glTF or .blend", SOURCES);
    if (input) setForm((f) => (f ? { ...f, input } : f));
  };

  // A .blend source, chosen or typed, has its collections read for the Collection list.
  const blendInput = form && isBlend(form.input) ? form.input : "";
  useEffect(() => {
    setForm((f) => (f ? { ...f, collections: [], collection: "" } : f));
    if (!blendInput) return;
    let current = true;
    const timer = setTimeout(() => {
      listCollections(blendInput)
        .then((collections) => {
          if (current) setForm((f) => (f && f.input === blendInput ? { ...f, collections, collection: collections[0]?.name ?? "" } : f));
        })
        .catch((error) => current && fail(error));
    }, 300);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [blendInput]);

  const choose = async (field: "folder" | "skeleton" | "bones") => {
    const picked =
      field === "folder"
        ? await pickFolder("Choose the folder for the converted files")
        : field === "skeleton"
          ? await pickFile("Choose the skeleton to move the model onto", "Skeletons", ["chr"])
          : await pickFile("Choose a bone mapping file", "Bone mapping", ["txt"]);
    if (picked) setForm((f) => (f ? { ...f, [field]: picked } : f));
  };

  const runConvert = async () => {
    if (!form) return;
    const { input, folder, collection, skeleton, bones, textureFolder, height } = form;
    setForm(null);
    setBusy(true);
    setWarnings(null);
    setStatus({ text: `Converting ${collection || fileName(input)}…`, error: false });
    try {
      const result = await convert(input, folder, {
        collection: collection || undefined,
        skeleton: skeleton || undefined,
        bones: bones || undefined,
        textureFolder: textureFolder.trim() || undefined,
        height: Number(height) > 0 ? Number(height) : undefined,
      });
      // The source is unchanged: a side already showing it stays. The converted file is new.
      setLeft((panel) => showing(panel, { path: input, collection: collection || undefined, animation: panel.model?.animation }));
      setRight({ ...EMPTY, model: { path: result.files[0], written: Date.now() } });
      setClip(0);
      setStatus({ text: result.summary, error: false });
      setWarnings(result.warnings);
    } catch (error) {
      fail(error);
    } finally {
      setBusy(false);
    }
  };

  const nothing = !left.model && !right.model;
  const both = Boolean(left.model && right.model);
  const clips = (right.info?.clips.length ?? 0) >= (left.info?.clips.length ?? 0) ? right.info?.clips : left.info?.clips;
  const missing = form
    ? [
        ...(form.input.trim() ? [] : ["a source"]),
        ...(isBlend(form.input) && !form.collection ? ["a collection"] : []),
        ...(form.folder.trim() ? [] : ["an output folder"]),
      ]
    : [];
  const ready = form !== null && missing.length === 0;

  return (
    <>
      <CompareView left={left.model} right={right.model} clip={clip} turns={turns} onLoaded={onLoaded} />
      {both && <div className="divider" />}
      {nothing && !form && (
        <div className="empty">
          <div>
            Convert a model, or open a source and a converted model to compare them.
            <br />
            The source shows on the left, the converted model on the right.
          </div>
        </div>
      )}
      {inApp && (
        <div className="bar" ref={barRef} data-busy={busy ? "yes" : "no"}>
          <button
            onClick={() => {
              setToolsOpen(false);
              setOpening(null);
              setForm(form ? null : BLANK);
            }}
            disabled={busy}
            aria-expanded={form !== null}
          >
            Convert…
          </button>
          <button
            onClick={() => {
              setForm(null);
              setOpening(null);
              setToolsOpen(!toolsOpen);
            }}
            disabled={busy && !toolsOpen}
            aria-expanded={toolsOpen}
            title="Run any of the program's commands: fit clips, author, package, reshape, animation files and more"
          >
            Tools…
          </button>
          <button onClick={() => openSide("left")} disabled={busy}>
            Open source…
          </button>
          <button onClick={() => openSide("right")} disabled={busy}>
            Open converted…
          </button>
          <button onClick={openAnimation} disabled={busy || nothing}>
            Animation…
          </button>
          {clips && clips.length > 1 && (
            <select aria-label="Animation clip" value={clip} onChange={(e) => setClip(Number(e.target.value))}>
              {clips.map((name, i) => (
                <option key={i} value={i}>
                  {name}
                </option>
              ))}
            </select>
          )}
          {both && (
            <button onClick={() => setTurns((t) => (t + 1) % 4)} title="Turn the converted model a quarter turn, to face it like the source">
              Turn right side
            </button>
          )}
          <div className="spacer" />
          <div className={status.error ? "status error" : "status"} role="status" title={status.text}>
            {busy && progress ? `${status.text} ${progress}` : status.text}
          </div>
          {busySince !== null && <Elapsed since={busySince} />}
          {busy && <div className="progress" role="progressbar" aria-label="Working" />}
          {warnings && warnings.length > 0 && (
            <button onClick={() => setWarnings(null)} title="Hide the warnings">
              {warnings.length} warning{warnings.length === 1 ? "" : "s"} ×
            </button>
          )}
        </div>
      )}
      {form && (
        <form
          className="sheet"
          onSubmit={(e) => {
            e.preventDefault();
            if (ready) void runConvert();
          }}
        >
          <div className="row">
            <label className="name" htmlFor="convert-source">
              Source
            </label>
            <input
              id="convert-source"
              type="text"
              autoFocus
              value={form.input}
              placeholder="The .obj, .glb or .blend file to convert"
              onChange={(e) => setForm({ ...form, input: e.target.value })}
            />
            <button type="button" onClick={chooseInput}>
              Choose…
            </button>
          </div>
          {isBlend(form.input) && (
            <div className="row">
              <label className="name" htmlFor="convert-collection">
                Collection
              </label>
              <select id="convert-collection" value={form.collection} onChange={(e) => setForm({ ...form, collection: e.target.value })}>
                {form.collections.length === 0 && <option value="">Reading the file…</option>}
                {form.collections.map((c) => (
                  <option key={c.name} value={c.name}>
                    {c.name} ({c.objects} object{c.objects === 1 ? "" : "s"})
                  </option>
                ))}
              </select>
            </div>
          )}
          <div className="row">
            <label className="name" htmlFor="convert-output_folder">
              Output folder
            </label>
            <input
              id="convert-output_folder"
              type="text"
              value={form.folder}
              placeholder="The folder to write the converted files into"
              onChange={(e) => setForm({ ...form, folder: e.target.value })}
            />
            <button type="button" onClick={() => choose("folder")}>
              Choose…
            </button>
          </div>
          <div className="row">
            <label className="name" htmlFor="convert-skeleton">
              Skeleton (optional)
            </label>
            <input
              id="convert-skeleton"
              type="text"
              value={form.skeleton}
              placeholder="Keep the model's own bones"
              onChange={(e) => setForm({ ...form, skeleton: e.target.value, bones: e.target.value ? form.bones : "" })}
            />
            <button type="button" onClick={() => choose("skeleton")}>
              Choose…
            </button>
          </div>
          {form.skeleton && (
            <div className="row">
              <label className="name" htmlFor="convert-bones">
                Bone mapping (optional)
              </label>
              <input
                id="convert-bones"
                type="text"
                value={form.bones}
                placeholder="Guess from the bone names"
                onChange={(e) => setForm({ ...form, bones: e.target.value })}
              />
              <button type="button" onClick={() => choose("bones")}>
                Choose…
              </button>
            </div>
          )}
          <div className="row">
            <label className="name" htmlFor="convert-texture_folder">
              Texture folder (optional)
            </label>
            <input
              id="convert-texture_folder"
              type="text"
              value={form.textureFolder}
              placeholder="The textures' folder where the files are used"
              onChange={(e) => setForm({ ...form, textureFolder: e.target.value })}
            />
          </div>
          <div className="row">
            <label className="name" htmlFor="convert-height">
              Height (m) (optional)
            </label>
            <input
              id="convert-height"
              type="text"
              inputMode="decimal"
              value={form.height}
              placeholder="How tall it should stand, such as 2.18"
              onChange={(e) => setForm({ ...form, height: e.target.value })}
            />
          </div>
          <div className="row end">
            <span className="hint">
              {isBlend(form.input) && form.collections.length === 0 ? "Reading the file's collections…" : needs(missing)}
            </span>
            <button type="button" onClick={() => setForm(null)}>
              Cancel
            </button>
            <button type="submit" className="primary" disabled={!ready}>
              Convert
            </button>
          </div>
        </form>
      )}
      {opening && (
        <form
          className="sheet open"
          onSubmit={(e) => {
            e.preventDefault();
            openCollection();
          }}
        >
          <div className="row">
            <label className="name" htmlFor="open-collection">
              Collection
            </label>
            <select
              id="open-collection"
              data-field="collection"
              autoFocus
              value={opening.collection}
              onChange={(e) => setOpening({ ...opening, collection: e.target.value })}
            >
              {opening.collections.length === 0 && <option value="">Reading the file…</option>}
              {opening.collections.map((c) => (
                <option key={c.name} value={c.name}>
                  {c.name} ({c.objects} object{c.objects === 1 ? "" : "s"})
                </option>
              ))}
            </select>
          </div>
          <div className="row end">
            <span className="hint">
              {opening.collections.length === 0
                ? "Reading the file's collections…"
                : `${fileName(opening.path)} holds many models: choose the collection to show as the ${opening.side === "left" ? "source" : "converted model"}.`}
            </span>
            <button type="button" onClick={() => setOpening(null)}>
              Cancel
            </button>
            <button type="submit" className="primary" disabled={!opening.collection}>
              Open
            </button>
          </div>
        </form>
      )}
      {toolsOpen && !form && !opening && (
        <ToolsSheet
          onClose={() => setToolsOpen(false)}
          onBusy={(running, text, error) => {
            setBusy(running);
            setStatus({ text, error });
          }}
        />
      )}
      {warnings && warnings.length > 0 && !form && !toolsOpen && !opening && (
        <ul className="sheet warnings">
          {warnings.map((w, i) => (
            <li key={i}>{w}</li>
          ))}
        </ul>
      )}
      {left.model && (
        <div className="label left">
          <div className="title">Source: {title(left.model)}</div>
          <div className="detail">{describe(left, left.model.collection ? progress : "")}</div>
        </div>
      )}
      {right.model && (
        <div className="label right">
          <div className="title">Converted: {title(right.model)}</div>
          <div className="detail">{describe(right, right.model.collection ? progress : "")}</div>
        </div>
      )}
    </>
  );
}
