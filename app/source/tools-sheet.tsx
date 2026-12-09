import { useEffect, useRef, useState } from "react";
import { pickFile, pickFolder, pickSave, runTool, toolList, type Tool, type ToolField } from "./commands";
import { needs } from "./needs";

/** Words for a field's name: fit_clips → "Fit clips". */
function words(name: string): string {
  const text = name.replace(/_/g, " ");
  return text.charAt(0).toUpperCase() + text.slice(1);
}

function extensions(kind: string): string[] {
  const at = kind.indexOf(":");
  return at < 0 ? [] : kind.slice(at + 1).split(",").filter(Boolean);
}

/** The choosers a field of this kind offers. */
function Choosers({ field, value, set }: { field: ToolField; value: string; set: (v: string) => void }) {
  const kind = field.kind.split(":")[0];
  const label = words(field.name);
  const add = (picked: string | null) => {
    if (picked) set(value.trim() ? `${value.trim()};${picked}` : picked);
  };
  const file = async () => {
    const ext = extensions(field.kind);
    const picked = await pickFile(label, ext.length ? ext.map((e) => `.${e}`).join(", ") : "Files", ext.length ? ext : ["*"]);
    if (picked) set(picked);
  };
  switch (kind) {
    case "file":
      return (
        <button type="button" onClick={file}>
          Choose…
        </button>
      );
    case "save":
      return (
        <button type="button" onClick={async () => set((await pickSave(label, extensions(field.kind))) ?? value)}>
          Choose…
        </button>
      );
    case "folder":
      return (
        <button type="button" onClick={async () => set((await pickFolder(label)) ?? value)}>
          Choose…
        </button>
      );
    case "path":
      return (
        <>
          <button type="button" onClick={async () => set((await pickFile(label, "Files", ["*"])) ?? value)}>
            File…
          </button>
          <button type="button" onClick={async () => set((await pickFolder(label)) ?? value)}>
            Folder…
          </button>
        </>
      );
    case "folders":
      return (
        <button type="button" onClick={async () => add(await pickFolder(label))}>
          Add…
        </button>
      );
    case "files": {
      const ext = extensions(field.kind);
      return (
        <button type="button" onClick={async () => add(await pickFile(label, ext.map((e) => `.${e}`).join(", "), ext.length ? ext : ["*"]))}>
          Add…
        </button>
      );
    }
    default:
      return null;
  }
}

/** A form for any command of the program, built from its list of commands and fields. */
export function ToolsSheet({ onClose, onBusy }: { onClose: () => void; onBusy: (busy: boolean, text: string, error: boolean) => void }) {
  const [tools, setTools] = useState<Tool[]>([]);
  const [chosen, setChosen] = useState("");
  const [values, setValues] = useState<Record<string, string>>({});
  const [report, setReport] = useState<{ text: string; error: boolean } | null>(null);
  const [running, setRunning] = useState(false);
  const reportRef = useRef<HTMLPreElement>(null);

  // A finished run's report is brought into view.
  useEffect(() => {
    if (report) reportRef.current?.scrollIntoView({ block: "nearest" });
  }, [report]);

  useEffect(() => {
    toolList()
      .then((list) => {
        setTools(list);
        setChosen((c) => c || list[0]?.name || "");
      })
      .catch((e) => setReport({ text: String(e), error: true }));
  }, []);

  const tool = tools.find((t) => t.name === chosen);
  const missing = tool ? tool.fields.filter((f) => f.required && (values[f.name] ?? "").trim() === "").map((f) => words(f.name).toLowerCase()) : [];
  const ready = Boolean(tool) && missing.length === 0;

  const run = async () => {
    if (!tool) return;
    setRunning(true);
    setReport(null);
    onBusy(true, `Running ${words(tool.name).toLowerCase()}…`, false);
    try {
      const args: Record<string, string> = {};
      for (const f of tool.fields) {
        const v = (values[f.name] ?? "").trim();
        if (v) args[f.name] = v;
      }
      const text = await runTool(tool.name, args);
      setReport({ text, error: false });
      onBusy(false, `${words(tool.name)} finished`, false);
    } catch (e) {
      setReport({ text: String(e), error: true });
      onBusy(false, `${words(tool.name)} failed`, true);
    } finally {
      setRunning(false);
    }
  };

  return (
    <form
      className="sheet tools"
      onSubmit={(e) => {
        e.preventDefault();
        if (ready && !running) void run();
      }}
    >
      <label className="row">
        <span className="name">Command</span>
        <select
          autoFocus
          value={chosen}
          onChange={(e) => {
            setChosen(e.target.value);
            setValues({});
            setReport(null);
          }}
        >
          {tools.length === 0 && <option value="">Reading the list…</option>}
          {tools.map((t) => (
            <option key={t.name} value={t.name}>
              {words(t.name)}
            </option>
          ))}
        </select>
      </label>
      {tool && <p className="about">{tool.description}</p>}
      {tool?.fields.map((f) => (
        <div className="row" key={`${tool.name}.${f.name}`} title={f.description}>
          <label className="name" htmlFor={`field-${f.name}`}>
            {words(f.name)}
            {f.required ? "" : " (optional)"}
          </label>
          <input
            id={`field-${f.name}`}
            type="text"
            value={values[f.name] ?? ""}
            placeholder={f.description}
            onChange={(e) => setValues({ ...values, [f.name]: e.target.value })}
          />
          <Choosers field={f} value={values[f.name] ?? ""} set={(v) => setValues((old) => ({ ...old, [f.name]: v }))} />
        </div>
      ))}
      <div className="row end">
        <span className="hint">{running ? "" : needs(missing)}</span>
        <button type="button" onClick={onClose}>
          Close
        </button>
        <button type="submit" className="primary" disabled={!ready || running}>
          {running ? "Running…" : "Run"}
        </button>
      </div>
      {report && (
        <pre ref={reportRef} className={report.error ? "report error" : "report"} role="status">
          {report.text}
        </pre>
      )}
    </form>
  );
}
