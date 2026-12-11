import { useEffect, useMemo, useRef, useState, type DragEvent, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import "./file-pane.css";

/** Minimum shape required by the reusable file pane. Additional entry metadata is preserved. */
export interface FilePaneEntry {
  name: string;
  path: string;
  kind: "directory" | "file" | "symlink" | "other";
  size?: number;
  modifiedAt?: string | number | Date;
}

export interface FilePaneLabels {
  ariaLabel: string;
  currentDirectory: string;
  name: string;
  modified: string;
  size: string;
  kind: string;
  search: string;
  searchPlaceholder: string;
  listView: string;
  gridView: string;
  loading: string;
  noMatches: string;
  actions: string;
  closeActions: string;
  folder: string;
  file: string;
  item: string;
  items: string;
  noActions: string;
  download: string;
  upload: string;
  viewMode: string;
  filesAndFolders: string;
}

export interface FilePaneColumn<T extends FilePaneEntry> {
  /** Stable identifier for sorting and React keys. */
  id: string;
  label: string;
  /** Value rendered in the cell. The name column is also used as the primary navigation target. */
  render: (entry: T) => ReactNode;
  /** Primitive used for sorting. Columns without this function are not sortable. */
  sortValue?: (entry: T) => string | number | null | undefined;
  className?: string;
}

export interface FilePaneAction<T extends FilePaneEntry = FilePaneEntry> {
  id: string;
  label: string;
  disabled?: (entry: T) => boolean;
}

export interface FilePaneDragPayload {
  source: "local" | "remote";
  path: string;
  name: string;
  kind: FilePaneEntry["kind"];
}

export interface FilePaneProps<T extends FilePaneEntry> {
  entries: readonly T[];
  currentPath: string;
  onPathChange: (path: string) => void;
  /** Called when a directory is activated (double click, Enter, or grid card activation). */
  onNavigate: (entry: T) => void;
  selectedPath?: string | null;
  onSelectionChange?: (entry: T | null) => void;
  onUpload?: () => void;
  onDownload?: (entry: T) => void;
  /** Dispatches toolbar and row action identifiers; this component performs no backend work. */
  onAction?: (actionId: string, entry?: T) => void;
  toolbarActions?: readonly FilePaneAction<T>[];
  rowActions?: readonly FilePaneAction<T>[];
  columns?: readonly FilePaneColumn<T>[];
  loading?: boolean;
  emptyMessage?: string;
  className?: string;
  /** Initial display mode. Users can switch modes from the pane toolbar. */
  defaultView?: "list" | "grid";
  labels: FilePaneLabels;
  dragSource?: "local" | "remote";
  dragDirectories?: boolean;
  onDropEntry?: (entry: FilePaneDragPayload) => void;
}

type SortState = { column: string; direction: "ascending" | "descending" };
type Breadcrumb = { label: string; path: string };

function breadcrumbs(path: string): Breadcrumb[] {
  const normalized = path || "/";
  const drive = /^([a-z]:)[\\/]/i.exec(normalized)?.[1];
  const absolute = /^[\\/]/.test(normalized);
  const parts = (drive ? normalized.slice(drive.length + 1) : normalized).split(/[\\/]+/).filter(Boolean);
  const root = drive ? `${drive}\\` : absolute ? "/" : "";
  const result: Breadcrumb[] = [{ label: drive ?? (absolute ? "/" : (parts.shift() ?? "/")), path: root }];
  let accumulated = result[0].path || result[0].label;
  for (const part of parts) {
    accumulated = accumulated === "/" ? `/${part}` : `${accumulated.replace(/[\\/]$/, "")}/${part}`;
    result.push({ label: part, path: accumulated });
  }
  return result;
}

function formatSize(size?: number): string {
  if (size === undefined) return "—";
  if (size < 1024) return `${size} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = size / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) { value /= 1024; unit += 1; }
  return `${value.toFixed(value >= 10 ? 0 : 1)} ${units[unit]}`;
}

function formatModified(value?: string | number | Date): string {
  if (value === undefined) return "—";
  const date = value instanceof Date ? value : new Date(value);
  return Number.isNaN(date.getTime()) ? String(value) : date.toLocaleString();
}

function defaultColumns<T extends FilePaneEntry>(labels: FilePaneLabels): FilePaneColumn<T>[] {
  return [
    { id: "name", label: labels.name, render: (entry) => entry.name, sortValue: (entry) => entry.name },
    { id: "modified", label: labels.modified, render: (entry) => formatModified(entry.modifiedAt), sortValue: (entry) => entry.modifiedAt instanceof Date ? entry.modifiedAt.getTime() : entry.modifiedAt, className: "file-pane-modified" },
    { id: "size", label: labels.size, render: (entry) => entry.kind === "directory" ? "—" : formatSize(entry.size), sortValue: (entry) => entry.size, className: "file-pane-size" },
    { id: "kind", label: labels.kind, render: (entry) => entry.kind === "directory" ? labels.folder : labels.file, sortValue: (entry) => entry.kind },
  ];
}

/** A controlled, backend-agnostic file/directory browser pane. */
export function FilePane<T extends FilePaneEntry>({
  entries,
  currentPath,
  onPathChange,
  onNavigate,
  selectedPath,
  onSelectionChange,
  onUpload,
  onDownload,
  onAction,
  toolbarActions = [],
  rowActions = [],
  columns,
  loading = false,
  emptyMessage = "This folder is empty.",
  className = "",
  defaultView = "list",
  labels,
  dragSource,
  dragDirectories = false,
  onDropEntry,
}: FilePaneProps<T>) {
  const [query, setQuery] = useState("");
  const [view, setView] = useState<"list" | "grid">(defaultView);
  const [sort, setSort] = useState<SortState>({ column: "name", direction: "ascending" });
  const [internalSelectedPath, setInternalSelectedPath] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ entry: T; x: number; y: number } | null>(null);
  const [dragOver, setDragOver] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);
  const menuTriggerRef = useRef<HTMLElement | null>(null);
  const activeSelectedPath = selectedPath === undefined ? internalSelectedPath : selectedPath;
  const visibleColumns = useMemo(() => columns?.length ? columns : defaultColumns<T>(labels), [columns, labels]);
  const crumbs = useMemo(() => breadcrumbs(currentPath), [currentPath]);
  const sortedEntries = useMemo(() => {
    const needle = query.trim().toLocaleLowerCase();
    const column = visibleColumns.find((candidate) => candidate.id === sort.column);
    return entries
      .filter((entry) => entry.name.toLocaleLowerCase().includes(needle))
      .slice()
      .sort((left, right) => {
        // Keep directories grouped before files for easier browsing.
        if (left.kind !== right.kind) return left.kind === "directory" ? -1 : 1;
        const a = column?.sortValue?.(left) ?? "";
        const b = column?.sortValue?.(right) ?? "";
        const comparison = typeof a === "number" && typeof b === "number"
          ? a - b
          : String(a).localeCompare(String(b), undefined, { numeric: true, sensitivity: "base" });
        return sort.direction === "ascending" ? comparison : -comparison;
      });
  }, [entries, query, sort, visibleColumns]);
  const canShowRowMenu = Boolean(onDownload || rowActions.length);

  useEffect(() => {
    if (menu) menuRef.current?.querySelector<HTMLButtonElement>("[role='menuitem']")?.focus();
  }, [menu]);

  function dismissMenu() {
    setMenu(null);
    menuTriggerRef.current?.focus();
  }

  function select(entry: T) {
    if (selectedPath === undefined) setInternalSelectedPath(entry.path);
    onSelectionChange?.(entry);
  }

  function activate(entry: T) {
    select(entry);
    if (entry.kind === "directory") onNavigate(entry);
  }

  function openMenu(event: MouseEvent, entry: T) {
    if (!actionItems(entry).length) return;
    event.preventDefault();
    menuTriggerRef.current = event.currentTarget as HTMLElement;
    setMenu({ entry, x: Math.min(event.clientX, window.innerWidth - 220), y: Math.min(event.clientY, window.innerHeight - 220) });
  }

  function keyActivate(event: KeyboardEvent<HTMLElement>, entry: T) {
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      activate(entry);
    } else if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
      event.preventDefault();
      const rect = event.currentTarget.getBoundingClientRect();
      menuTriggerRef.current = event.currentTarget;
      setMenu({ entry, x: Math.min(rect.left, window.innerWidth - 220), y: Math.min(rect.bottom, window.innerHeight - 220) });
    }
  }

  function startDrag(event: DragEvent<HTMLElement>, entry: T) {
    if (!dragSource) return;
    const payload: FilePaneDragPayload = { source: dragSource, path: entry.path, name: entry.name, kind: entry.kind };
    event.dataTransfer.setData("application/x-quantaflow-entry", JSON.stringify(payload));
    event.dataTransfer.effectAllowed = "copy";
  }

  function acceptDrop(event: DragEvent<HTMLElement>) {
    if (!onDropEntry || !Array.from(event.dataTransfer.types).includes("application/x-quantaflow-entry")) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = "copy";
    setDragOver(true);
  }

  function receiveDrop(event: DragEvent<HTMLElement>) {
    if (!onDropEntry) return;
    const value = event.dataTransfer.getData("application/x-quantaflow-entry");
    setDragOver(false);
    if (!value) return;
    event.preventDefault();
    try {
      const payload = JSON.parse(value) as FilePaneDragPayload;
      if ((payload.source === "local" || payload.source === "remote") && payload.source !== dragSource && typeof payload.path === "string" && typeof payload.name === "string") {
        onDropEntry(payload);
      }
    } catch { /* Ignore malformed drag data from outside QuantaFlow. */ }
  }

  function toggleSort(column: FilePaneColumn<T>) {
    if (!column.sortValue) return;
    setSort((current) => ({ column: column.id, direction: current.column === column.id && current.direction === "ascending" ? "descending" : "ascending" }));
  }

  function actionItems(entry: T): FilePaneAction<T>[] {
    const items = [...rowActions];
    if (onDownload && entry.kind === "file") items.unshift({ id: "download", label: labels.download });
    return items.filter((action) => !action.disabled?.(entry));
  }

  return (
    <section className={`file-pane ${className} ${dragOver ? "is-drop-target" : ""}`.trim()} aria-label={labels.ariaLabel}
      onDragOver={acceptDrop} onDragLeave={(event) => { const next = event.relatedTarget as Node | null; if (!next || !event.currentTarget.contains(next)) setDragOver(false); }} onDrop={receiveDrop}>
      <header className="file-pane-toolbar">
        <nav className="file-pane-breadcrumbs" aria-label={labels.currentDirectory}>
          {crumbs.map((crumb, index) => (
            <span className="file-pane-crumb-wrap" key={`${crumb.path}:${index}`}>
              {index > 0 && <span className="file-pane-separator" aria-hidden="true">/</span>}
              <button type="button" className="file-pane-crumb" aria-current={index === crumbs.length - 1 ? "location" : undefined} onClick={() => onPathChange(crumb.path || "/")} title={crumb.path || "/"}>{crumb.label}</button>
            </span>
          ))}
        </nav>
        <div className="file-pane-controls">
          <label className="file-pane-search">
            <span aria-hidden="true">⌕</span>
            <span className="file-pane-visually-hidden">{labels.search}</span>
            <input type="search" value={query} onChange={(event) => setQuery(event.target.value)} placeholder={labels.searchPlaceholder} />
          </label>
          {onUpload && <button type="button" className="file-pane-button file-pane-upload" onClick={onUpload}>{labels.upload}</button>}
          {toolbarActions.map((action) => <button type="button" className="file-pane-button" key={action.id} onClick={() => onAction?.(action.id)}>{action.label}</button>)}
          <div className="file-pane-view-toggle" role="group" aria-label={labels.viewMode}>
            <button type="button" aria-pressed={view === "list"} aria-label={labels.listView} onClick={() => setView("list")}>☷</button>
            <button type="button" aria-pressed={view === "grid"} aria-label={labels.gridView} onClick={() => setView("grid")}>▦</button>
          </div>
        </div>
      </header>

      {loading ? (
        <div className="file-pane-state" role="status"><span className="file-pane-spinner" aria-hidden="true" />{labels.loading}</div>
      ) : sortedEntries.length === 0 ? (
        <div className="file-pane-state" role="status">{query ? labels.noMatches : emptyMessage}</div>
      ) : view === "list" ? (
        <div className="file-pane-table-wrap">
          <table className="file-pane-table">
            <thead><tr>{visibleColumns.map((column) => <th className={column.className} key={column.id} scope="col" aria-sort={sort.column === column.id ? sort.direction : undefined}>
              {column.sortValue ? <button type="button" className="file-pane-sort" onClick={() => toggleSort(column)}>{column.label}<span aria-hidden="true">{sort.column === column.id ? (sort.direction === "ascending" ? " ↑" : " ↓") : " ↕"}</span></button> : column.label}
            </th>)}{canShowRowMenu && <th className="file-pane-actions-heading"><span className="file-pane-visually-hidden">Actions</span></th>}</tr></thead>
            <tbody>{sortedEntries.map((entry) => <tr key={entry.path} draggable={Boolean(dragSource && (entry.kind === "file" || (dragDirectories && entry.kind === "directory")))} onDragStart={(event) => startDrag(event, entry)} className={activeSelectedPath === entry.path ? "is-selected" : ""} onContextMenu={(event) => openMenu(event, entry)}>
              {visibleColumns.map((column, index) => <td className={column.className} key={column.id}>
                {index === 0 ? <button type="button" className="file-pane-entry-name" onClick={() => select(entry)} onDoubleClick={() => entry.kind === "directory" && onNavigate(entry)} onKeyDown={(event) => keyActivate(event, entry)} aria-current={activeSelectedPath === entry.path ? "true" : undefined}>
                  <span className={`file-pane-icon ${entry.kind}`} aria-hidden="true">{entry.kind === "directory" ? "▰" : entry.kind === "symlink" ? "↗" : "▤"}</span><span>{column.render(entry)}</span>
                </button> : column.render(entry)}
              </td>)}
              {canShowRowMenu && <td className="file-pane-action-cell">{actionItems(entry).length > 0 && <button type="button" className="file-pane-row-menu" aria-label={`${labels.actions}: ${entry.name}`} aria-haspopup="menu" onClick={(event) => { const rect = event.currentTarget.getBoundingClientRect(); menuTriggerRef.current = event.currentTarget; setMenu({ entry, x: Math.min(rect.right - 180, window.innerWidth - 220), y: Math.min(rect.bottom, window.innerHeight - 220) }); }}>•••</button>}</td>}
            </tr>)}</tbody>
          </table>
        </div>
      ) : (
        <div className="file-pane-grid" role="list" aria-label={labels.filesAndFolders}>
          {sortedEntries.map((entry) => <button type="button" role="listitem" key={entry.path} draggable={Boolean(dragSource && (entry.kind === "file" || (dragDirectories && entry.kind === "directory")))} onDragStart={(event) => startDrag(event, entry)} className={`file-pane-card ${activeSelectedPath === entry.path ? "is-selected" : ""}`} onClick={() => select(entry)} onDoubleClick={() => entry.kind === "directory" && onNavigate(entry)} onKeyDown={(event) => keyActivate(event, entry)} onContextMenu={(event) => { menuTriggerRef.current = event.currentTarget; openMenu(event, entry); }}>
            <span className={`file-pane-icon ${entry.kind}`} aria-hidden="true">{entry.kind === "directory" ? "▰" : "▤"}</span><span className="file-pane-card-name">{entry.name}</span><span className="file-pane-card-meta">{entry.kind === "directory" ? labels.folder : formatSize(entry.size)}</span>
          </button>)}
        </div>
      )}
      {!loading && <footer className="file-pane-footer"><span>{sortedEntries.length} {sortedEntries.length === 1 ? labels.item : labels.items}</span><span className="file-pane-path" title={currentPath}>{currentPath || "/"}</span></footer>}

      {menu && <>
        <button type="button" className="file-pane-menu-dismiss" aria-label={labels.closeActions} onClick={dismissMenu} />
        <div className="file-pane-context-menu" role="menu" ref={menuRef} style={{ left: menu.x, top: menu.y }} onKeyDown={(event) => { if (event.key === "Escape") dismissMenu(); }}>
          {actionItems(menu.entry).map((action) => <button type="button" role="menuitem" key={action.id} onClick={() => { if (action.id === "download") onDownload?.(menu.entry); else onAction?.(action.id, menu.entry); dismissMenu(); }}>{action.label}</button>)}
          {!actionItems(menu.entry).length && <span className="file-pane-no-actions">{labels.noActions}</span>}
        </div>
      </>}
    </section>
  );
}

export default FilePane;
