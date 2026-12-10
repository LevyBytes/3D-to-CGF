// What the window asks of the program behind it.
//
// Inside the app these are Tauri commands. In a plain browser (used for automated
// screenshots of the view) models are fetched from URLs and the other commands are absent.

import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";

export const inApp = "__TAURI_INTERNALS__" in window;

/** A model to show: its file, the collection to take from a .blend file, and an
 * animation database to play on it. */
export interface ModelRef {
  path: string;
  collection?: string;
  animation?: string;
  /** When a conversion wrote the file, so a side already showing it loads it again. */
  written?: number;
}

export interface Converted {
  files: string[];
  summary: string;
  warnings: string[];
}

export interface Collection {
  name: string;
  objects: number;
}

export interface ConvertOptions {
  collection?: string;
  skeleton?: string;
  bones?: string;
  textureFolder?: string;
  /** How tall the model should stand, in metres. */
  height?: number;
}

/** A model as binary glTF, whatever format its file is in. */
export async function loadModel(model: ModelRef): Promise<ArrayBuffer> {
  if (!inApp) {
    const response = await fetch(model.path);
    if (!response.ok) throw new Error(`${model.path}: ${response.status} ${response.statusText}`);
    return response.arrayBuffer();
  }
  return invoke<ArrayBuffer>("load_model", {
    path: model.path,
    animation: model.animation ?? null,
    collection: model.collection ?? null,
  });
}

export async function convert(input: string, outputFolder: string, options: ConvertOptions): Promise<Converted> {
  return invoke<Converted>("convert", {
    input,
    outputFolder,
    skeleton: options.skeleton ?? null,
    bones: options.bones ?? null,
    collection: options.collection ?? null,
    textureFolder: options.textureFolder ?? null,
    height: options.height ?? null,
  });
}

/** The collections of a .blend file that hold objects, by name. */
export async function listCollections(path: string): Promise<Collection[]> {
  return invoke<Collection[]>("list_collections", { path });
}

/** What a long read is doing now, or "" when none is running or outside the app. */
export async function readProgress(): Promise<string> {
  if (!inApp) return "";
  return invoke<string>("progress");
}

export function isBlend(path: string): boolean {
  return path.toLowerCase().endsWith(".blend");
}

// When the window is driven over MCP, the chooser a button opens takes its answer from the
// driver instead of showing the system's dialog. undefined: no answer waiting.
let driven: string | null | undefined;

/** Give the next chooser this answer (null: as if it were cancelled). */
export function answerNextChooser(path: string | null) {
  driven = path;
}

/** Whether an answer given for a chooser is still waiting (no chooser took it). */
export function takeUnusedAnswer(): boolean {
  const unused = driven !== undefined;
  driven = undefined;
  return unused;
}

function drivenAnswer(): { answer: string | null } | null {
  if (driven === undefined) return null;
  const answer = driven;
  driven = undefined;
  return { answer };
}

/** Every file chooser offers all files too, after its own types. */
const ALL_FILES = { name: "All files", extensions: ["*"] };

export async function pickFile(title: string, name: string, extensions: string[]): Promise<string | null> {
  const given = drivenAnswer();
  if (given) return given.answer;
  const filters = extensions.includes("*") ? [ALL_FILES] : [{ name, extensions }, ALL_FILES];
  const picked = await open({ title, multiple: false, filters });
  return typeof picked === "string" ? picked : null;
}

export const SOURCES = ["obj", "glb", "blend"];
export const MODELS = [...SOURCES, "cgf", "cgfm", "cga", "cgam", "skin", "skinm", "chr"];

export async function pickFolder(title: string): Promise<string | null> {
  const given = drivenAnswer();
  if (given) return given.answer;
  const picked = await open({ title, directory: true, multiple: false });
  return typeof picked === "string" ? picked : null;
}

/** A file to write, chosen in the save dialog. */
export async function pickSave(title: string, extensions: string[]): Promise<string | null> {
  const given = drivenAnswer();
  if (given) return given.answer;
  const filters = extensions.length > 0 ? [{ name: extensions.map((e) => `.${e}`).join(", "), extensions }] : undefined;
  return save({ title, filters });
}

/** One field of a command. Its kind says what its text names:
 * `file:<ext,…>` a file to read, `save:<ext>` a file to write, `folder`, `path` (file or
 * folder), `folders` or `files:<ext,…>` (several, joined with ';'), or `text`. */
export interface ToolField {
  name: string;
  kind: string;
  description: string;
  required: boolean;
}

export interface Tool {
  name: string;
  description: string;
  fields: ToolField[];
}

/** Every command of the program, from the same table the MCP server lists. */
export async function toolList(): Promise<Tool[]> {
  return invoke<Tool[]>("tool_list");
}

/** Run a command with its fields' text; resolves to its report. */
export async function runTool(name: string, args: Record<string, string>): Promise<string> {
  return invoke<string>("run_tool", { name, arguments: args });
}
