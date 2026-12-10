// Driving the window over MCP, while a person watches it.
//
// The program's MCP server (started as `3dtocgf mcp --window`) asks the page to describe
// itself, press a button or fill a field; the page does it through its own buttons and
// fields, exactly as a person would, and answers through the `ui_reply` command. A button
// that opens a chooser takes the driver's answer instead of the system's dialog.

import { invoke } from "@tauri-apps/api/core";
import { answerNextChooser, inApp, takeUnusedAnswer } from "./commands";

type Args = Record<string, string | undefined>;

const pause = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Words compared without case, a trailing ellipsis or "(optional)". */
function plain(text: string): string {
  return text
    .replace(/\(optional\)/i, "")
    .replace(/(…|\.\.\.)\s*$/, "")
    .replace(/_/g, " ")
    .trim()
    .toLowerCase();
}

function shown(el: Element): boolean {
  return (el as HTMLElement).getClientRects().length > 0;
}

function buttonsIn(scope: ParentNode): HTMLButtonElement[] {
  return [...scope.querySelectorAll("button")].filter(shown);
}

/** A form row's field: its name (the id without its prefix), label and control. */
interface Row {
  row: HTMLElement;
  name: string;
  label: string;
  control: HTMLInputElement | HTMLSelectElement | null;
}

function rows(): Row[] {
  return [...document.querySelectorAll<HTMLElement>("form.sheet .row")].filter(shown).map((row) => {
    const control = row.querySelector<HTMLInputElement | HTMLSelectElement>("input, select");
    const label = row.querySelector(".name")?.textContent?.trim() ?? "";
    const id = control?.id ?? "";
    const name = control?.dataset.field ?? id.replace(/^(field|convert)-/, "") ?? "";
    return { row, name: name || plain(label).replace(/ /g, "_"), label, control };
  });
}

function findRow(field: string): Row | undefined {
  const want = plain(field);
  return rows().find((r) => r.control && (plain(r.name) === want || plain(r.label) === want));
}

function findControl(field: string): HTMLInputElement | HTMLSelectElement | null {
  const row = findRow(field);
  if (row?.control) return row.control;
  const want = plain(field);
  return [...document.querySelectorAll<HTMLInputElement | HTMLSelectElement>("[aria-label]")].find((e) => shown(e) && plain(e.getAttribute("aria-label") ?? "") === want) ?? null;
}

function setControl(el: HTMLInputElement | HTMLSelectElement, value: string) {
  if (el instanceof HTMLSelectElement) {
    const option = [...el.options].find((o) => o.value === value || plain(o.textContent ?? "") === plain(value) || plain(o.textContent ?? "").startsWith(plain(value)));
    if (!option) throw new Error(`no entry ${JSON.stringify(value)}; the entries are: ${[...el.options].map((o) => o.textContent).join(", ")}`);
    Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!.call(el, option.value);
    el.dispatchEvent(new Event("change", { bubbles: true }));
  } else {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  }
}

function busy(): boolean {
  return document.querySelector(".bar")?.getAttribute("data-busy") === "yes" || buttonsIn(document).some((b) => b.textContent?.trim() === "Running…");
}

function state() {
  const bar = document.querySelector(".bar");
  const sheet = document.querySelector<HTMLElement>("form.sheet");
  const report = document.querySelector(".sheet .report");
  const status = document.querySelector(".bar .status");
  const side = (which: string) => {
    const label = document.querySelector(`.label.${which}`);
    return label ? { title: label.querySelector(".title")?.textContent ?? "", detail: label.querySelector(".detail")?.textContent ?? "" } : null;
  };
  return {
    busy: busy(),
    status: status?.textContent ?? "",
    statusIsError: status?.classList.contains("error") ?? false,
    elapsed: document.querySelector(".bar .elapsed")?.textContent ?? null,
    bar: bar ? buttonsIn(bar).map((b) => ({ label: b.textContent?.trim(), enabled: !b.disabled })) : [],
    clip: (document.querySelector('select[aria-label="Animation clip"]') as HTMLSelectElement | null)?.selectedOptions[0]?.textContent ?? null,
    form: sheet
      ? {
          kind: sheet.classList.contains("tools") ? "tools" : sheet.classList.contains("open") ? "open" : "convert",
          about: sheet.querySelector(".about")?.textContent ?? "",
          needs: sheet.querySelector(".hint")?.textContent ?? "",
          fields: rows()
            .filter((r) => r.control)
            .map((r) => ({
              name: r.name,
              label: r.label.replace(/\s*\(optional\)/, ""),
              required: !/\(optional\)/.test(r.label),
              value: r.control!.value,
              choices: r.control instanceof HTMLSelectElement ? [...r.control.options].map((o) => o.textContent) : undefined,
              buttons: buttonsIn(r.row).map((b) => b.textContent?.trim()),
            })),
          buttons: buttonsIn(sheet)
            .filter((b) => !b.closest(".row")?.querySelector("input, select"))
            .map((b) => ({ label: b.textContent?.trim(), enabled: !b.disabled })),
        }
      : null,
    report: report ? { text: report.textContent ?? "", error: report.classList.contains("error") } : null,
    warnings: [...document.querySelectorAll(".sheet.warnings li")].map((li) => li.textContent),
    left: side("left"),
    right: side("right"),
  };
}

async function idle(seconds: number): Promise<boolean> {
  const until = performance.now() + seconds * 1000;
  await pause(150);
  while (busy()) {
    if (performance.now() > until) return false;
    await pause(100);
  }
  return true;
}

const handlers: Record<string, (args: Args) => Promise<unknown>> = {
  ui_state: async () => state(),

  ui_click: async ({ label, field, answer, wait }) => {
    if (!label) throw new Error("ui_click needs a label");
    let scope: ParentNode = document;
    if (field) {
      const row = findRow(field);
      if (!row) throw new Error(`no field ${JSON.stringify(field)}; the fields are: ${rows().filter((r) => r.control).map((r) => r.name).join(", ")}`);
      scope = row.row;
    }
    // An exact label first (the bar's "Convert…" against the form's "Convert"); otherwise
    // the words alone, a button of the open form before one of the bar.
    const want = plain(label);
    const candidates = buttonsIn(scope);
    const matching = candidates.filter((b) => plain(b.textContent ?? "") === want);
    const button = candidates.find((b) => b.textContent?.trim() === label.trim()) ?? matching.find((b) => b.closest("form.sheet")) ?? matching[0];
    if (!button) {
      const labels = [...new Set(buttonsIn(scope).map((b) => b.textContent?.trim()))];
      throw new Error(`no button ${JSON.stringify(label)}${field ? ` in the ${field} row` : ""}; the buttons are: ${labels.join(", ")}`);
    }
    if (button.disabled) throw new Error(`the ${label} button cannot be pressed now`);
    if (answer !== undefined) answerNextChooser(answer === "" ? null : answer);
    button.click();
    await pause(300);
    const unused = answer !== undefined && takeUnusedAnswer();
    const finished = wait === "yes" ? await idle(600) : true;
    return { ...state(), note: unused ? "the button opened no chooser, so the answer was not used" : undefined, timedOut: !finished || undefined };
  },

  ui_set: async ({ field, value }) => {
    if (!field) throw new Error("ui_set needs a field");
    const el = findControl(field);
    if (!el) throw new Error(`no field ${JSON.stringify(field)}; the fields are: ${rows().filter((r) => r.control).map((r) => r.name).join(", ")}`);
    setControl(el, value ?? "");
    await pause(200);
    return state();
  },

  ui_key: async ({ key }) => {
    if (!key) throw new Error("ui_key needs a key, such as Escape");
    const target = document.activeElement ?? document.body;
    target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    await pause(200);
    return state();
  },

  ui_wait: async ({ seconds }) => {
    const finished = await idle(Number(seconds) > 0 ? Number(seconds) : 600);
    return { ...state(), timedOut: !finished || undefined };
  },
};

declare global {
  interface Window {
    __tocgf?: { run: (id: number, name: string, args: Args) => Promise<void> };
  }
}

/** Make the page answer the program's MCP server. */
export function startDriving() {
  if (!inApp) return;
  window.__tocgf = {
    run: async (id, name, args) => {
      let result: string;
      try {
        const handler = handlers[name];
        if (!handler) throw new Error(`the window has no tool ${name}`);
        result = JSON.stringify({ ok: await handler(args ?? {}) });
      } catch (error) {
        result = JSON.stringify({ error: error instanceof Error ? error.message : String(error) });
      }
      await invoke("ui_reply", { id, result });
    },
  };
  // The program holds the MCP server's requests until the page can answer them.
  invoke("ui_ready").catch(() => {});
}
