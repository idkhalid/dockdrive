import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import logoText from "./assets/DockDrive-LogoText.png";
import {
  ArrowDown, ArrowLeft, ArrowUp, Check, ChevronDown, Cloud, Copy, Download, Eye, File, Folder, FolderOpen, Grid2X2, HardDrive,
  Info, LayoutDashboard, List, LockKeyhole, MoreHorizontal, Music2, Pause, Pencil, Play, Plus,
  RefreshCw, Search, Server, Settings, Shuffle, Trash2, Upload, UserRound, X
} from "lucide-react";

type Page = "Overview" | "Files" | "Transfers" | "Sync" | "Accounts" | "Settings";

const nav = [
  ["Overview", LayoutDashboard], ["Files", File], ["Transfers", Shuffle], ["Sync", RefreshCw],
  ["Accounts", UserRound], ["Settings", Settings]
] as const;

const providers = [
  { name: "Google Drive", used: "12.4 GB", total: "15 GB", width: "83%", tone: "bg-yellow-400", icon: "G" },
  { name: "Telegram", used: "8.7 GB", total: "Unlimited", width: "75%", tone: "bg-sky-500", icon: "T" },
  { name: "Local", used: "124 GB", total: "476 GB", width: "30%", tone: "bg-slate-600", icon: "L" }
];

function Sidebar({ page, setPage }: { page: Page; setPage: (page: Page) => void }) {
  return <aside className="flex w-56 shrink-0 flex-col border-r border-line bg-panel px-3 py-5">
    <div className="mb-7 px-3"><img src={logoText} alt="Dock Drive" className="h-10 w-auto" /></div>
    <nav className="space-y-1">{nav.map(([name, Icon]) => <button key={name} onClick={() => setPage(name)} className={`nav-item ${page === name ? "active" : ""}`}><Icon size={17} />{name}</button>)}</nav>
    <div className="mt-auto flex items-center gap-2 px-3 text-xs text-slate-600"><span className="h-2.5 w-2.5 rounded-full bg-emerald-500" />Local Server Connected</div>
  </aside>;
}

function StorageCards() {
  return <div className="grid grid-cols-1 gap-3 lg:grid-cols-3">{providers.map(provider => <div className="card p-4" key={provider.name}>
    <div className="mb-4 flex items-center gap-3 font-semibold"><span className={`flex h-6 w-6 items-center justify-center rounded-full ${provider.tone} text-xs font-bold text-white`}>{provider.icon}</span>{provider.name}</div>
    <p className="mb-2 text-sm">{provider.used} / {provider.total}</p><div className="h-1.5 overflow-hidden rounded-full bg-slate-200"><div className="h-full rounded-full bg-brand" style={{ width: provider.width }} /></div>
    <p className="mt-4 flex items-center gap-1.5 text-xs text-slate-600"><span className="h-2 w-2 rounded-full bg-emerald-500" />Connected</p>
  </div>)}</div>;
}

function Overview() { return <PageFrame title="Overview" subtitle="Your storage, in one place."><StorageCards /><div className="mt-4 grid gap-3 lg:grid-cols-[1.35fr_1fr]"><section className="card p-4"><div className="mb-3 flex items-center justify-between"><h2 className="font-semibold">Recent Activity</h2><button className="text-sm text-slate-700">View all <span className="text-lg">→</span></button></div>{[[Folder,"Projects","from Google Drive","2 minutes ago"],[Music2,"Music Collection.mp3","from Telegram","5 minutes ago"],[File,"Design Spec.pdf","from Local","12 minutes ago"]].map(([Icon, name, source, time]) => { const ItemIcon = Icon as typeof Folder; return <div key={name as string} className="flex items-center gap-3 border-t border-line py-3 first:border-0"><ItemIcon className="h-5 w-5 text-blue-500" /><div className="min-w-0 flex-1"><p className="text-sm font-medium">{name as string}</p><p className="text-xs text-slate-600">{source as string}</p></div><span className="text-xs text-slate-600">{time as string}</span><Check className="h-4 w-4 rounded-full bg-emerald-500 p-0.5 text-white" /></div>})}</section><section className="card p-4"><div className="mb-5 flex justify-between"><h2 className="font-semibold">Transfer Summary</h2><span className="text-xs text-slate-600">Last 24 hours</span></div><div className="flex gap-8"><Metric value="24.8 GB" label="Uploaded" icon={<ArrowUp className="text-blue-600" size={16} />} /><Metric value="18.1 GB" label="Downloaded" icon={<ArrowDown className="text-emerald-500" size={16} />} /></div><div className="mt-6 flex h-16 items-end gap-1 overflow-hidden"><div className="h-7 w-full rounded-t-full bg-blue-100" /><div className="h-11 w-full rounded-t-full bg-blue-200" /><div className="h-5 w-full rounded-t-full bg-emerald-100" /><div className="h-9 w-full rounded-t-full bg-blue-200" /><div className="h-14 w-full rounded-t-full bg-blue-300" /><div className="h-8 w-full rounded-t-full bg-emerald-200" /></div></section></div></PageFrame>; }

function Metric({ value, label, icon }: { value: string; label: string; icon: React.ReactNode }) { return <div><p className="text-xl font-bold">{value}</p><p className="mt-1 flex items-center gap-1 text-xs text-slate-700">{icon}{label}</p></div>; }

const files = [[Folder,"Design","Google Drive","-","Dec 21, 2026 21:14"],[Folder,"Development","Local","-","Dec 20, 2026 17:32"],[Folder,"Media","Telegram","-","Dec 20, 2026 15:47"],[File,"README.md","Local","4 KB","Dec 19, 2026 12:20"],[Play,"setup.exe","Google Drive","12.5 MB","Dec 18, 2026 19:03"],[File,"wallpaper.jpg","Telegram","2.1 MB","Dec 17, 2026 22:11"],[File,"notes.txt","Local","8 KB","Dec 16, 2026 10:25"]] as const;

function Files() { const [selected, setSelected] = useState("Media"); return <PageFrame title="Files" toolbar={<><label className="relative"><Search className="absolute left-3 top-2.5 h-4 w-4 text-slate-500" /><input className="h-9 w-52 rounded-md border border-line bg-slate-50 pl-9 text-xs outline-none focus:border-blue-500" placeholder="Search files..." /></label><button className="icon-button"><List size={17} /></button><button className="icon-button"><Grid2X2 size={17} /></button><button className="icon-button w-auto gap-2 px-3"><Folder size={17} />New folder</button><button className="primary-button"><Upload size={17} />Upload</button></>}><p className="mb-7 text-sm">All files <span className="mx-1">/</span><b>Projects</b></p><div className="grid min-h-[430px] grid-cols-1 lg:grid-cols-[1fr_200px]"><div className="overflow-auto"><table className="w-full min-w-[620px] text-sm"><thead><tr className="table-head"><th className="p-3">Name</th><th className="p-3">Location</th><th className="p-3">Size</th><th className="p-3">Modified</th></tr></thead><tbody>{files.map(([Icon, name, location, size, modified]) => { const RowIcon = Icon; return <tr className={`table-row cursor-pointer ${selected === name ? "bg-blue-100" : ""}`} key={name} onClick={() => setSelected(name)}><td className="p-3"><span className="flex items-center gap-3"><RowIcon className="h-4 w-4 text-amber-400" />{name}</span></td><td className="p-3 text-xs">{location}</td><td className="p-3 text-xs">{size}</td><td className="p-3 text-xs">{modified}</td></tr>})}</tbody></table></div><FileDetails name={selected} /></div></PageFrame>; }

function FileDetails({ name }: { name: string }) { return <aside className="border-l border-line p-3"><div className="flex h-28 flex-col items-center justify-center rounded-lg border border-line bg-slate-50"><Folder className="h-12 w-12 fill-blue-400 text-blue-500" /><b className="mt-2">{name}</b><span className="text-xs text-slate-600">Folder • 0 items</span></div><dl className="mt-4 space-y-3 text-xs"><div><dt className="font-semibold">Location</dt><dd>Telegram</dd></div><div><dt className="font-semibold">Modified</dt><dd>Dec 20, 2026 15:47</dd></div><div><dt className="font-semibold">Size</dt><dd>-</dd></div></dl><div className="mt-5 flex items-center gap-3 rounded-lg border border-line bg-slate-50 p-3 text-xs"><LockKeyhole size={17} /><span><b className="block">Encrypted</b>No</span><Info className="ml-auto" size={15} /></div></aside>; }

function Transfers() { return <PageFrame title="Transfers" toolbar={<><button className="icon-button"><Pause size={17} /></button><button className="icon-button"><X size={17} /></button></>}><div className="mb-5 flex gap-6 border-b border-line text-sm"><button className="border-b-2 border-blue-600 pb-2 font-medium">All</button><button>Uploads</button><button>Downloads</button></div><table className="w-full min-w-[670px] text-sm"><thead><tr className="table-head"><th className="p-3">Name</th><th className="p-3">Direction</th><th className="p-3">Provider</th><th className="p-3">Progress</th><th className="p-3">Size</th><th className="p-3">Speed</th><th className="p-3">Actions</th></tr></thead><tbody>{[[File,"Project Archive.zip","Upload","Google Drive","70%","2.5 GB","5.1 MB/s",Pause],[Music2,"Episode 1.mp4","Download","Telegram","35%","1.1 GB","2.3 MB/s",Play],[File,"Holiday.jpg","Upload","Local","100%","3.8 MB","-",MoreHorizontal]].map(([Icon,name,direction,provider,progress,size,speed,Action]) => { const RowIcon=Icon as typeof File, Act=Action as typeof Pause; return <tr className="table-row" key={name as string}><td className="p-3"><span className="flex items-center gap-2"><RowIcon size={16} className="text-blue-500" />{name as string}</span></td><td className="p-3 text-xs"><span className="flex gap-1">{direction === "Upload" ? <ArrowUp size={15} className="text-blue-600" /> : <ArrowDown size={15} className="text-blue-600" />}{direction as string}</span></td><td className="p-3 text-xs">{provider as string}</td><td className="p-3"><span className="flex items-center gap-2"><span className="h-1.5 w-14 overflow-hidden rounded bg-slate-200"><span className={`block h-full rounded ${progress === "100%" ? "bg-emerald-500" : "bg-blue-500"}`} style={{ width: progress as string }} /></span><small>{progress as string}</small></span></td><td className="p-3 text-xs">{size as string}</td><td className="p-3 text-xs">{speed as string}</td><td className="p-3"><Act size={17} /></td></tr>})}</tbody></table><div className="mt-28 flex justify-between border-t border-line pt-4 text-xs text-slate-600"><span className="flex gap-2"><HardDrive size={16} />Queue: 3 items • 1 active, 1 paused</span><span>Max concurrent: 3 <ChevronDown className="inline" size={14} /></span></div></PageFrame>; }

function Sync() { return <PageFrame title="Sync"><section className="card flex flex-wrap items-center gap-4 p-4"><RefreshCw className="h-9 w-9 text-blue-500" /><div className="mr-auto"><b>Google Drive → Local</b><p className="text-xs text-slate-600">Two-way • Last run: Dec 20, 2026 14:32</p></div><select className="rounded-md border border-line bg-white px-3 py-2 text-sm"><option>Two-way</option></select><button className="primary-button">Preview changes</button></section><h2 className="mt-4 mb-2 font-semibold">Changes Preview</h2><div className="grid gap-3 md:grid-cols-3"><Status icon={<Plus />} count="2" label="New items" tone="bg-emerald-50" /><Status icon={<RefreshCw />} count="3" label="Updated items" tone="bg-blue-50" /><Status icon={<Info />} count="1" label="Conflict" tone="bg-amber-50" /></div><div className="mt-3 grid gap-3 lg:grid-cols-[1fr_235px]"><table className="card w-full text-sm"><thead><tr className="table-head"><th className="p-3">Name</th><th className="p-3">Type</th></tr></thead><tbody>{[[Folder,"Assets","New"],[File,"config.json","Updated"],[File,"banner.png","Updated"],[File,"readme.md","Conflict"]].map(([Icon,name,type]) => { const RowIcon=Icon as typeof File; return <tr className="table-row" key={name as string}><td className="p-2 px-3"><RowIcon className="mr-3 inline h-4 w-4 text-blue-500" />{name as string}</td><td className="p-2"><span className={`rounded px-1.5 py-0.5 text-xs ${type === "New" ? "bg-emerald-100 text-emerald-700" : type === "Conflict" ? "bg-orange-100 text-orange-700" : "bg-blue-100 text-blue-700"}`}>{type as string}</span></td></tr>})}</tbody></table><aside className="rounded-lg border border-amber-100 bg-amber-50 p-3 text-sm"><b className="flex items-center gap-2"><Info size={17} className="text-amber-500" />Conflict Detected</b><p className="my-3 text-xs">Both sides have been modified.</p><select className="w-full rounded border border-line bg-white p-1.5 text-xs"><option>Keep Local Version</option></select><button className="mt-3 w-full rounded border border-line bg-white py-1.5 text-xs">Apply</button></aside></div><div className="mt-3 flex items-center justify-between border-t border-line pt-3 text-xs text-slate-600"><span className="flex gap-2"><Info size={16} className="text-blue-600" />Destructive changes will be applied after confirmation.</span><button className="primary-button py-1.5">Run Sync</button></div></PageFrame>; }

function Status({ icon, count, label, tone }: { icon: React.ReactNode; count: string; label: string; tone: string }) { return <div className={`rounded-lg p-3 ${tone}`}><div className="flex gap-3 text-blue-600">{icon}<div><b className="block text-lg text-ink">{count}</b><span className="text-xs text-slate-700">{label}</span></div></div></div>; }

type Account = { id: string; email: string; status: string };
type ConnectEvent = { status: "connected" | "error"; message: string };
const isTauri = "__TAURI_INTERNALS__" in window;

function Accounts() {
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [message, setMessage] = useState("");
  const [connecting, setConnecting] = useState(false);
  const [disconnectTarget, setDisconnectTarget] = useState<Account | null>(null);
  const [disconnecting, setDisconnecting] = useState(false);
  const load = () => { if (isTauri) invoke<Account[]>("list_google_accounts").then(setAccounts).catch(error => setMessage(String(error))); };
  useEffect(() => { let unlisten: (() => void) | undefined; load(); if (isTauri) listen<ConnectEvent>("google-connect-result", event => { setConnecting(false); setMessage(event.payload.message); load(); }).then(listener => { unlisten = listener; }); return () => unlisten?.(); }, []);
  useEffect(() => {
    if (!disconnectTarget) return;
    const close = (event: KeyboardEvent) => { if (event.key === "Escape" && !disconnecting) setDisconnectTarget(null); };
    window.addEventListener("keydown", close);
    return () => window.removeEventListener("keydown", close);
  }, [disconnectTarget, disconnecting]);
  const connect = async () => { setMessage(""); setConnecting(true); try { await invoke("connect_google_drive"); } catch (error) { setConnecting(false); setMessage(String(error)); } };
  const disconnect = async () => {
    if (!disconnectTarget) return;
    setDisconnecting(true);
    setMessage("");
    try {
      await invoke("disconnect_google_drive", { accountId: disconnectTarget.id });
      setDisconnectTarget(null);
      load();
    } catch (error) {
      setMessage(String(error));
    } finally {
      setDisconnecting(false);
    }
  };
  return <PageFrame title="Accounts" subtitle="Connect storage providers securely."><section className="card max-w-3xl p-5"><div className="flex flex-wrap items-center gap-4"><span className="flex h-11 w-11 items-center justify-center rounded-full bg-blue-50 text-lg font-bold text-blue-600">G</span><div className="mr-auto"><h2 className="font-semibold">Google Drive</h2><p className="text-sm text-slate-600">OAuth 2.0 connection with PKCE.</p></div><button className="primary-button disabled:cursor-not-allowed disabled:bg-slate-400" disabled={!isTauri || connecting} onClick={connect}>{connecting ? "Waiting for Google..." : "Add Account"}</button></div>{!isTauri && <p className="mt-4 rounded-md bg-amber-50 p-3 text-sm text-amber-800">Google Drive connection is available only in the Tauri desktop app.</p>}{message && <p className="mt-4 rounded-md bg-slate-50 p-3 text-sm text-slate-700">{message}</p>}</section><section className="mt-5 max-w-3xl"><h2 className="mb-3 font-semibold">Connected Accounts</h2>{accounts.length === 0 ? <div className="card p-8 text-center text-sm text-slate-600">No Google Drive accounts connected.</div> : <div className="card divide-y divide-line">{accounts.map(account => <div className="flex items-center gap-3 p-4" key={account.id}><Cloud className="text-blue-600" size={20} /><div className="mr-auto"><b className="block text-sm">{account.email}</b><span className="text-xs text-emerald-600">{account.status}</span></div><button className="rounded-md border border-line px-3 py-1.5 text-sm hover:bg-slate-50" onClick={() => setDisconnectTarget(account)}>Disconnect</button></div>)}</div>}</section>{disconnectTarget && <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/40 p-4" role="dialog" aria-modal="true" aria-labelledby="disconnect-title">
      <div className="w-full max-w-md rounded-lg bg-white p-5 shadow-xl">
        <h2 id="disconnect-title" className="font-semibold">Disconnect Google Drive?</h2>
        <p className="mt-3 text-sm text-slate-700">Disconnect <b className="break-all">{disconnectTarget.email}</b>? Its Google token will be revoked and removed from this device. Remote files will not be deleted.</p>
        <div className="mt-5 flex justify-end gap-2">
          <button className="rounded-md border border-line px-3 py-2 text-sm hover:bg-slate-50 disabled:opacity-50" disabled={disconnecting} onClick={() => setDisconnectTarget(null)}>Cancel</button>
          <button className="rounded-md bg-red-600 px-3 py-2 text-sm font-medium text-white hover:bg-red-700 disabled:bg-red-300" disabled={disconnecting} onClick={() => void disconnect()}>{disconnecting ? "Disconnecting..." : "Disconnect"}</button>
        </div>
      </div>
    </div>}</PageFrame>;
}

type GoogleFile = { id: string; name: string; mime_type: string; size: number | null; modified_time: string | null };
type GoogleFilePage = { next_page_token: string | null; files: GoogleFile[] };
type TransferProgressEvent = { id: string; name: string; direction: "upload" | "download"; transferred: number; total: number | null };
type Toast = { tone: "success" | "error"; message: string };
const GOOGLE_FOLDER_MIME = "application/vnd.google-apps.folder";

function formatBytes(size: number | null) {
  if (size === null) return "-";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = size;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) { value /= 1024; unit += 1; }
  return `${unit === 0 ? value : value.toFixed(1)} ${units[unit]}`;
}

function formatModified(value: string | null) {
  if (!value) return "-";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleString(undefined, { month: "short", day: "numeric", year: "numeric", hour: "2-digit", minute: "2-digit" });
}

function formatEpoch(seconds: number | null) {
  if (seconds === null) return "-";
  const date = new Date(seconds * 1000);
  if (Number.isNaN(date.getTime())) return "-";
  return date.toLocaleString(undefined, { month: "short", day: "numeric", year: "numeric", hour: "2-digit", minute: "2-digit" });
}

const PREVIEW_IMAGE_EXTENSIONS: Record<string, string> = { png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp", bmp: "image/bmp", avif: "image/avif" };
const PREVIEW_VIDEO_EXTENSIONS: Record<string, string> = { mp4: "video/mp4", m4v: "video/mp4", webm: "video/webm", ogv: "video/ogg", mov: "video/quicktime" };

function previewMime(file: GoogleFile): string | null {
  if (file.mime_type === GOOGLE_FOLDER_MIME || file.mime_type.startsWith("application/vnd.google-apps.")) return null;
  if (file.mime_type.startsWith("image/") || file.mime_type.startsWith("video/")) return file.mime_type;
  return previewMimeByName(file.name);
}

function previewMimeByName(name: string): string | null {
  const extension = name.split(".").pop()?.toLowerCase() ?? "";
  return PREVIEW_IMAGE_EXTENSIONS[extension] ?? PREVIEW_VIDEO_EXTENSIONS[extension] ?? null;
}

type FileSource = "google" | "local";

function SourceTabs({ source, onChange }: { source: FileSource; onChange: (source: FileSource) => void }) {
  return <div className="mb-4 inline-flex rounded-md border border-line bg-slate-50 p-0.5 text-xs">
    {([["google", "Google Drive"], ["local", "Local"]] as const).map(([value, label]) => <button type="button" key={value} className={`rounded px-3 py-1.5 ${source === value ? "bg-white font-medium shadow-sm" : "text-slate-600 hover:text-ink"}`} onClick={() => onChange(value)}>{label}</button>)}
  </div>;
}

function GoogleFiles({ onOpenAccounts, source, onSourceChange }: { onOpenAccounts: () => void; source: FileSource; onSourceChange: (source: FileSource) => void }) {
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [accountId, setAccountId] = useState("");
  const [folderPath, setFolderPath] = useState<{ id: string; name: string }[]>([]);
  const [files, setFiles] = useState<GoogleFile[]>([]);
  const [nextToken, setNextToken] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState("");
  const [search, setSearch] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [downloadingId, setDownloadingId] = useState("");
  const [copyingId, setCopyingId] = useState("");
  const [newFolderOpen, setNewFolderOpen] = useState(false);
  const [newFolderName, setNewFolderName] = useState("");
  const [creatingFolder, setCreatingFolder] = useState(false);
  const [uploading, setUploading] = useState(false);
  const [renameOpen, setRenameOpen] = useState(false);
  const [renameName, setRenameName] = useState("");
  const [renaming, setRenaming] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<GoogleFile | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [contextMenu, setContextMenu] = useState<{ x: number; y: number; file: GoogleFile } | null>(null);
  const [transfer, setTransfer] = useState<{ direction: "upload" | "download"; name: string; transferred: number; total: number | null } | null>(null);
  const [toast, setToast] = useState<Toast | null>(null);
  const [preview, setPreview] = useState<{ url: string; mime: string; name: string } | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [loading, setLoading] = useState(false);
  const [loaded, setLoaded] = useState(false);

  const currentFolderId = folderPath.length > 0 ? folderPath[folderPath.length - 1].id : "root";

  const loadPage = async (id: string, folderId: string, token: string | null) => {
    setLoading(true);
    setError("");
    try {
      const page = await invoke<GoogleFilePage>("list_google_folder", { accountId: id, folderId, pageToken: token });
      setFiles(prev => token ? [...prev, ...page.files] : page.files);
      setNextToken(page.next_page_token);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setLoading(false);
      setLoaded(true);
    }
  };

  useEffect(() => {
    let cancelled = false;
    invoke<Account[]>("list_google_accounts").then(list => {
      if (cancelled) return;
      setAccounts(list);
      if (list.length > 0) setAccountId(list[0].id);
      else setLoaded(true);
    }).catch(reason => {
      if (cancelled) return;
      setError(String(reason));
      setLoaded(true);
    });
    return () => { cancelled = true; };
  }, []);

  useEffect(() => {
    if (!accountId) return;
    let cancelled = false;
    setFiles([]);
    setNextToken(null);
    setSelectedId("");
    setSearch("");
    setNotice("");
    setNewFolderOpen(false);
    setRenameOpen(false);
    setDeleteTarget(null);
    setContextMenu(null);
    setLoading(true);
    setError("");
    invoke<GoogleFilePage>("list_google_folder", { accountId, folderId: currentFolderId, pageToken: null }).then(page => {
      if (cancelled) return;
      setFiles(page.files);
      setNextToken(page.next_page_token);
    }).catch(reason => {
      if (!cancelled) setError(String(reason));
    }).finally(() => {
      if (cancelled) return;
      setLoading(false);
      setLoaded(true);
    });
    return () => { cancelled = true; };
  }, [accountId, currentFolderId]);

  useEffect(() => {
    if (!isTauri) return;
    let unlisten: (() => void) | undefined;
    listen<TransferProgressEvent>("transfer-progress", event => {
      setTransfer({ direction: event.payload.direction, name: event.payload.name, transferred: event.payload.transferred, total: event.payload.total });
    }).then(listener => { unlisten = listener; });
    return () => unlisten?.();
  }, []);

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => setToast(null), 4000);
    return () => window.clearTimeout(timer);
  }, [toast]);

  useEffect(() => () => { if (preview) URL.revokeObjectURL(preview.url); }, [preview]);

  useEffect(() => {
    const close = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      if (contextMenu) setContextMenu(null);
      if (deleteTarget && !deleting) setDeleteTarget(null);
      if (preview) setPreview(null);
      if (renameOpen && !renaming) {
        setRenameOpen(false);
        setRenameName("");
      }
    };
    window.addEventListener("keydown", close);
    return () => window.removeEventListener("keydown", close);
  }, [contextMenu, deleteTarget, deleting, preview, renameOpen, renaming]);

  const reload = () => { if (accountId) void loadPage(accountId, currentFolderId, null); };
  const downloadFile = async (file: GoogleFile) => {
    setDownloadingId(file.id);
    setError("");
    setNotice("");
    setToast(null);
    try {
      const result = await invoke<{ file_name: string; size: number }>("download_google_file", { accountId, fileId: file.id, fileName: file.name, size: file.size });
      setToast({ tone: "success", message: `Downloaded: ${result.file_name} (${formatBytes(result.size)})` });
    } catch (reason) {
      setToast({ tone: "error", message: String(reason) });
    } finally {
      setDownloadingId("");
      setTransfer(null);
    }
  };
  const copyFile = async (file: GoogleFile) => {
    if (!accountId) return;
    setCopyingId(file.id);
    setError("");
    setNotice("");
    setToast(null);
    try {
      await invoke("copy_google_file", { accountId, fileId: file.id, parentId: currentFolderId, name: `${file.name} copy` });
      setToast({ tone: "success", message: `Copied: ${file.name}` });
      reload();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setCopyingId("");
    }
  };
  const openPreview = async (file: GoogleFile) => {
    const mime = previewMime(file);
    if (!mime) return;
    setPreviewLoading(true);
    setError("");
    setToast(null);
    try {
      const buffer = await invoke<ArrayBuffer>("preview_google_file", { accountId, fileId: file.id, size: file.size });
      const url = URL.createObjectURL(new Blob([buffer], { type: mime }));
      setPreview({ url, mime, name: file.name });
    } catch (reason) {
      setToast({ tone: "error", message: String(reason) });
    } finally {
      setPreviewLoading(false);
    }
  };
  const createFolder = async () => {
    if (!accountId || !newFolderName.trim()) return;
    setCreatingFolder(true);
    setError("");
    setNotice("");
    try {
      const folder = await invoke<GoogleFile>("create_google_folder", { accountId, parentId: currentFolderId, name: newFolderName.trim() });
      setNewFolderOpen(false);
      setNewFolderName("");
      setNotice(`Created folder: ${folder.name}`);
      reload();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setCreatingFolder(false);
    }
  };
  const uploadFile = async () => {
    if (!accountId) return;
    setUploading(true);
    setError("");
    setNotice("");
    setToast(null);
    try {
      const uploaded = await invoke<GoogleFile | null>("upload_google_file", { accountId, parentId: currentFolderId });
      if (uploaded) {
        setToast({ tone: "success", message: `Uploaded: ${uploaded.name}` });
        reload();
      }
    } catch (reason) {
      setToast({ tone: "error", message: String(reason) });
    } finally {
      setUploading(false);
      setTransfer(null);
    }
  };
  const renameFile = async (file: GoogleFile) => {
    if (!accountId || !renameName.trim()) return;
    setRenaming(true);
    setError("");
    setNotice("");
    try {
      const updated = await invoke<GoogleFile>("rename_google_file", { accountId, fileId: file.id, name: renameName.trim() });
      setRenameOpen(false);
      setRenameName("");
      setNotice(`Renamed to: ${updated.name}`);
      reload();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setRenaming(false);
    }
  };
  const trashFile = async (file: GoogleFile) => {
    if (!accountId) return;
    setDeleting(true);
    setError("");
    setNotice("");
    try {
      await invoke("trash_google_file", { accountId, fileId: file.id });
      setDeleteTarget(null);
      setSelectedId("");
      setNotice(`Moved to trash: ${file.name}`);
      reload();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setDeleting(false);
    }
  };
  const visibleFiles = files.filter(file => file.name.toLowerCase().includes(search.toLowerCase()));
  const selectedFile = files.find(file => file.id === selectedId) ?? null;
  const selectedAccount = accounts.find(account => account.id === accountId) ?? null;
  const selectedPreviewMime = selectedFile ? previewMime(selectedFile) : null;
  const busy = uploading || downloadingId !== "";
  const transferPercent = transfer && transfer.total && transfer.total > 0 ? Math.min(100, Math.floor((transfer.transferred / transfer.total) * 100)) : null;

  return <PageFrame title="Files" toolbar={<><label className="relative"><Search className="absolute left-3 top-2.5 h-4 w-4 text-slate-500" /><input value={search} onChange={event => setSearch(event.target.value)} aria-label="Search files" className="h-9 w-52 rounded-md border border-line bg-slate-50 pl-9 text-xs outline-none focus:border-blue-500" placeholder="Search files..." /></label><button className="icon-button" onClick={reload} title="Refresh" aria-label="Refresh files"><RefreshCw size={17} /></button><button className="icon-button" title="List view" aria-label="List view"><List size={17} /></button><button className="icon-button" title="Grid view" aria-label="Grid view"><Grid2X2 size={17} /></button><button className="icon-button w-auto gap-2 px-3 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => { setNewFolderOpen(true); setNewFolderName(""); }}><Folder size={17} />New folder</button><button className="primary-button disabled:cursor-not-allowed disabled:bg-slate-400" disabled={busy} onClick={() => void uploadFile()}><Upload size={17} />{uploading ? (transfer?.direction === "upload" && transferPercent !== null ? `Uploading ${transferPercent}%` : "Uploading...") : "Upload"}</button></>}>
    <SourceTabs source={source} onChange={onSourceChange} />
    <div className="mb-7 flex flex-wrap items-center gap-2 text-sm">
      <button className="hover:text-blue-600" onClick={() => setFolderPath([])}>All files</button>
      <span>/</span>
      <b>{selectedAccount?.email ?? "Google Drive"}</b>
      {folderPath.map((folder, index) => <span key={folder.id} className="flex items-center gap-2"><span>/</span>{index === folderPath.length - 1 ? <b>{folder.name}</b> : <button className="hover:text-blue-600" onClick={() => setFolderPath(prev => prev.slice(0, index + 1))}>{folder.name}</button>}</span>)}
      {folderPath.length > 0 && <button className="icon-button" aria-label="Back to parent folder" title="Back" onClick={() => setFolderPath(prev => prev.slice(0, -1))}><ArrowLeft size={17} /></button>}
      {accounts.length > 1 && <select className="ml-auto rounded-md border border-line bg-white px-2 py-1 text-xs" value={accountId} onChange={event => { setFolderPath([]); setAccountId(event.target.value); }}>{accounts.map(account => <option key={account.id} value={account.id}>{account.email}</option>)}</select>}
    </div>
    {newFolderOpen && <form className="mb-4 flex flex-wrap items-center gap-2" onSubmit={event => { event.preventDefault(); void createFolder(); }}><input autoFocus value={newFolderName} onChange={event => setNewFolderName(event.target.value)} maxLength={255} aria-label="Folder name" className="h-9 w-64 rounded-md border border-line px-3 text-sm outline-none focus:border-blue-500" placeholder="Folder name" /><button type="submit" className="primary-button disabled:bg-slate-400" disabled={creatingFolder || !newFolderName.trim()}>{creatingFolder ? "Creating..." : "Create"}</button><button type="button" className="rounded-md border border-line px-3 py-2 text-sm hover:bg-slate-50" onClick={() => { setNewFolderOpen(false); setNewFolderName(""); }}>Cancel</button></form>}
    {error && <p className="mb-4 rounded-md bg-red-50 p-3 text-sm text-red-700">{error}</p>}
    {notice && <p className="mb-4 rounded-md bg-emerald-50 p-3 text-sm text-emerald-700">{notice}</p>}
    {loaded && accounts.length === 0 ? <div className="card flex flex-col items-center gap-3 p-10 text-center"><Cloud className="h-10 w-10 text-blue-500" /><div><h2 className="font-semibold">No Google Drive account connected</h2><p className="mt-1 text-sm text-slate-600">Connect an account to browse files stored by Dock Drive.</p></div><button className="primary-button" onClick={onOpenAccounts}>Open Accounts</button></div> : <div className="grid min-h-[430px] grid-cols-1 lg:grid-cols-[1fr_200px]"><div className="overflow-auto"><table className="w-full min-w-[620px] text-sm"><thead><tr className="table-head"><th className="p-3">Name</th><th className="p-3">Location</th><th className="p-3">Size</th><th className="p-3">Modified</th></tr></thead><tbody>{visibleFiles.map(file => { const isFolder = file.mime_type === GOOGLE_FOLDER_MIME; const RowIcon = isFolder ? Folder : File; return <tr className={`table-row cursor-pointer ${selectedId === file.id ? "bg-blue-100" : ""}`} key={file.id} onContextMenu={event => { event.preventDefault(); setSelectedId(file.id); setContextMenu({ x: Math.min(event.clientX, window.innerWidth - 190), y: Math.min(event.clientY, window.innerHeight - 160), file }); }} onClick={() => { if (isFolder) { setSelectedId(""); setFolderPath(prev => [...prev, { id: file.id, name: file.name }]); } else { setSelectedId(file.id); } }}><td className="p-3"><span className="flex items-center gap-3"><RowIcon className={`h-4 w-4 ${isFolder ? "text-amber-400" : "text-blue-500"}`} />{file.name}</span></td><td className="p-3 text-xs">Google Drive</td><td className="p-3 text-xs">{isFolder ? "-" : formatBytes(file.size)}</td><td className="p-3 text-xs">{formatModified(file.modified_time)}</td></tr>})}{loading && files.length === 0 && Array.from({ length: 4 }).map((_, index) => <tr key={`skeleton-${index}`} className="table-row"><td className="p-3" colSpan={4}><div className="h-4 animate-pulse rounded bg-slate-100" /></td></tr>)}{loading && files.length > 0 && <tr><td className="p-3 text-xs text-slate-600" colSpan={4}>Loading files...</td></tr>}{loaded && !loading && visibleFiles.length === 0 && <tr><td className="p-3 text-xs text-slate-600" colSpan={4}>No files found.</td></tr>}</tbody></table>{nextToken && <button className="m-3 rounded-md border border-line px-3 py-1.5 text-sm hover:bg-slate-50 disabled:opacity-50" disabled={loading} onClick={() => void loadPage(accountId, currentFolderId, nextToken)}>Load more</button>}</div><aside className="border-l border-line p-3">{selectedFile ? <><div className="flex h-28 flex-col items-center justify-center rounded-lg border border-line bg-slate-50"><Folder className="h-12 w-12 fill-blue-400 text-blue-500" /><b className="mt-2 break-all text-center text-sm">{selectedFile.name}</b><span className="text-xs text-slate-600">{selectedFile.mime_type === GOOGLE_FOLDER_MIME ? "Folder" : "File"}</span></div><dl className="mt-4 space-y-3 text-xs"><div><dt className="font-semibold">Location</dt><dd>Google Drive</dd></div><div><dt className="font-semibold">Modified</dt><dd>{formatModified(selectedFile.modified_time)}</dd></div><div><dt className="font-semibold">Size</dt><dd>{selectedFile.mime_type === GOOGLE_FOLDER_MIME ? "-" : formatBytes(selectedFile.size)}</dd></div></dl>{selectedPreviewMime && <button className="mb-2 flex w-full items-center justify-center gap-2 rounded-md border border-line px-3 py-2 text-sm hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy || previewLoading} onClick={() => void openPreview(selectedFile)}><Eye size={16} />{previewLoading ? "Loading preview..." : "Preview"}</button>}{selectedFile.mime_type === GOOGLE_FOLDER_MIME ? null : selectedFile.mime_type.startsWith("application/vnd.google-apps.") ? <p className="mt-4 text-xs text-slate-600">Google Docs export is not implemented yet.</p> : <button className="primary-button mt-4 w-full disabled:cursor-not-allowed disabled:bg-slate-400" disabled={busy || downloadingId === selectedFile.id} onClick={() => void downloadFile(selectedFile)}><Download size={16} />{downloadingId === selectedFile.id ? (transferPercent !== null ? `Downloading ${transferPercent}%` : "Downloading...") : "Download"}</button>}{renameOpen ? <form className="mt-3 space-y-2" onSubmit={event => { event.preventDefault(); void renameFile(selectedFile); }}><input autoFocus value={renameName} onChange={event => setRenameName(event.target.value)} maxLength={255} aria-label="New file name" className="h-9 w-full rounded-md border border-line px-3 text-xs outline-none focus:border-blue-500" placeholder="New name" /><div className="flex gap-2"><button type="submit" className="primary-button flex-1 py-1.5 disabled:bg-slate-400" disabled={busy || renaming || !renameName.trim()}>{renaming ? "Saving..." : "Save"}</button><button type="button" className="rounded-md border border-line px-3 py-1.5 text-xs hover:bg-slate-50" onClick={() => { setRenameOpen(false); setRenameName(""); }}>Cancel</button></div></form> : <div className="mt-3 flex gap-2"><button className="flex flex-1 items-center justify-center gap-1.5 rounded-md border border-line px-2 py-1.5 text-xs hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => { setRenameOpen(true); setRenameName(selectedFile.name); }}><Pencil size={14} />Rename</button><button className="flex flex-1 items-center justify-center gap-1.5 rounded-md border border-line px-2 py-1.5 text-xs text-red-600 hover:bg-red-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => setDeleteTarget(selectedFile)}><Trash2 size={14} />Delete</button></div>}</> : <p className="p-3 text-xs text-slate-600">Select a file to view details.</p>}<div className="mt-5 flex items-center gap-3 rounded-lg border border-line bg-slate-50 p-3 text-xs"><LockKeyhole size={17} /><span><b className="block">Encrypted</b>No</span><Info className="ml-auto" size={15} /></div></aside></div>}
    {(transfer || toast) && <div className="fixed bottom-4 right-4 z-[60] w-80 rounded-lg border border-line bg-white p-4 shadow-xl" role="status" aria-live="polite">
      {transfer ? <>
        <div className="flex items-center justify-between gap-2 text-sm font-medium"><span className="truncate">{transfer.direction === "upload" ? "Uploading" : "Downloading"}: {transfer.name || "..."}</span><span>{transferPercent !== null ? `${transferPercent}%` : ""}</span></div>
        <div className="mt-3 h-2 overflow-hidden rounded-full bg-slate-200"><div className={`h-full rounded-full ${transfer.direction === "upload" ? "bg-brand" : "bg-emerald-500"} ${transferPercent === null ? "animate-pulse" : ""}`} style={{ width: transferPercent !== null ? `${transferPercent}%` : "100%" }} /></div>
        <p className="mt-2 text-xs text-slate-600">{formatBytes(transfer.transferred)}{transfer.total ? ` of ${formatBytes(transfer.total)}` : ""}</p>
      </> : toast ? <div className="flex items-start gap-2 text-sm"><span className={toast.tone === "success" ? "text-emerald-600" : "text-red-600"}>{toast.tone === "success" ? <Check size={18} /> : <Info size={18} />}</span><p className="flex-1 break-words">{toast.message}</p><button aria-label="Dismiss notification" className="text-slate-400 hover:text-slate-600" onClick={() => setToast(null)}><X size={16} /></button></div> : null}
    </div>}
    {contextMenu && <>
      <div className="fixed inset-0 z-40" onClick={() => setContextMenu(null)} onContextMenu={event => { event.preventDefault(); setContextMenu(null); }} />
      <div className="fixed z-50 w-44 rounded-md border border-line bg-white py-1 text-sm shadow-lg" style={{ left: contextMenu.x, top: contextMenu.y }} onContextMenu={event => event.preventDefault()}>
        <button className="flex w-full items-center gap-2 px-3 py-2 text-left hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy || copyingId === contextMenu.file.id} onClick={() => { const file = contextMenu.file; setContextMenu(null); void copyFile(file); }}><Copy size={15} />{copyingId === contextMenu.file.id ? "Copying..." : "Copy"}</button>
        {contextMenu.file.mime_type !== GOOGLE_FOLDER_MIME && !contextMenu.file.mime_type.startsWith("application/vnd.google-apps.") && <button className="flex w-full items-center gap-2 px-3 py-2 text-left hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => { const file = contextMenu.file; setContextMenu(null); void downloadFile(file); }}><Download size={15} />Download</button>}
        <button className="flex w-full items-center gap-2 px-3 py-2 text-left hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => { const file = contextMenu.file; setContextMenu(null); setSelectedId(file.id); setRenameOpen(true); setRenameName(file.name); }}><Pencil size={15} />Rename</button>
        <button className="flex w-full items-center gap-2 px-3 py-2 text-left text-red-600 hover:bg-red-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => { const file = contextMenu.file; setContextMenu(null); setDeleteTarget(file); }}><Trash2 size={15} />Delete</button>
      </div>
    </>}
    {preview && <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/70 p-4" role="dialog" aria-modal="true" aria-label={`Preview ${preview.name}`} onClick={() => setPreview(null)}>
      <div className="flex max-h-[90vh] w-full max-w-4xl flex-col rounded-lg bg-white shadow-xl" onClick={event => event.stopPropagation()}>
        <div className="flex items-center justify-between gap-3 border-b border-line p-3">
          <b className="truncate text-sm">{preview.name}</b>
          <button className="icon-button" aria-label="Close preview" onClick={() => setPreview(null)}><X size={17} /></button>
        </div>
        <div className="flex flex-1 items-center justify-center overflow-auto bg-slate-950 p-3">
          {preview.mime.startsWith("image/") ? <img src={preview.url} alt={preview.name} className="max-h-[75vh] max-w-full object-contain" /> : <video src={preview.url} controls className="max-h-[75vh] max-w-full" />}
        </div>
      </div>
    </div>}
    {deleteTarget && <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/40 p-4" role="dialog" aria-modal="true" aria-labelledby="delete-title">
      <div className="w-full max-w-md rounded-lg bg-white p-5 shadow-xl">
        <div className="flex items-center gap-3"><Trash2 className="h-5 w-5 text-red-600" /><h2 id="delete-title" className="font-semibold">Move to trash?</h2></div>
        <p className="mt-3 text-sm text-slate-700">Move <b className="break-all">{deleteTarget.name}</b> to Google Drive trash?</p>
        <div className="mt-5 flex justify-end gap-2">
          <button className="rounded-md border border-line px-3 py-2 text-sm hover:bg-slate-50 disabled:opacity-50" disabled={deleting} onClick={() => setDeleteTarget(null)}>Cancel</button>
          <button className="inline-flex items-center gap-2 rounded-md bg-red-600 px-3 py-2 text-sm font-medium text-white hover:bg-red-700 disabled:bg-red-300" disabled={deleting} onClick={() => void trashFile(deleteTarget)}><Trash2 size={16} />{deleting ? "Moving..." : "Move to trash"}</button>
        </div>
      </div>
    </div>}
  </PageFrame>;
}

type GoogleQuota = { limit: number | null; usage: number; remaining: number | null };
type AccountQuota = { account: Account; quota: GoogleQuota | null; error: string };

function GoogleAccountRow({ entry }: { entry: AccountQuota }) {
  const { account, quota, error } = entry;
  const usagePercent = quota?.limit && quota.limit > 0 ? Math.min(100, (quota.usage / quota.limit) * 100) : 0;
  return <div className="rounded-md border border-line p-3">
    <div className="mb-2 flex items-center justify-between gap-2"><b className="truncate text-sm">{account.email}</b><span className="flex shrink-0 items-center gap-1 text-xs text-emerald-600"><span className="h-2 w-2 rounded-full bg-emerald-500" />Connected</span></div>
    {error ? <p className="text-xs text-red-700">{error}</p> : quota ? <>
      <p className="text-sm font-medium">{quota.remaining !== null ? `${formatBytes(quota.remaining)} remaining` : `${formatBytes(quota.usage)} used`}</p>
      <p className="mb-2 mt-0.5 text-xs text-slate-600">{quota.limit !== null ? `of ${formatBytes(quota.limit)} total` : "Total storage unavailable"}</p>
      <div className="h-1.5 overflow-hidden rounded-full bg-slate-200"><div className="h-full rounded-full bg-brand" style={{ width: `${usagePercent}%` }} /></div>
    </> : <p className="text-xs text-slate-600">Loading storage...</p>}
  </div>;
}

type TransferRecord = { id: string; name: string; direction: "upload" | "download" | "copy"; provider: string; status: "queued" | "running" | "paused" | "completed" | "error" | "interrupted" | "cancelled"; transferred: number; total: number | null; speed_bps: number | null; error: string | null };

function DesktopTransfers() {
  const [records, setRecords] = useState<TransferRecord[]>([]);
  const [tab, setTab] = useState<"all" | "upload" | "download" | "copy">("all");
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [retryingId, setRetryingId] = useState("");
  const [controlId, setControlId] = useState("");

  const load = useCallback(async () => {
    setError("");
    try {
      const list = await invoke<TransferRecord[]>("list_transfers");
      setRecords(list);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
    let unlisten: (() => void) | undefined;
    listen<TransferRecord>("transfer-progress", event => {
      const record = event.payload;
      setRecords(prev => {
        if (prev.some(item => item.id === record.id)) return prev.map(item => item.id === record.id ? record : item);
        return [record, ...prev].slice(0, 100);
      });
    }).then(listener => { unlisten = listener; });
    return () => unlisten?.();
  }, [load]);

  const clearCompleted = async () => {
    try {
      await invoke("clear_finished_transfers");
      setRecords(prev => prev.filter(record => record.status === "queued" || record.status === "running" || record.status === "paused"));
    } catch (reason) {
      setError(String(reason));
    }
  };

  const control = async (action: "pause_transfer" | "resume_transfer" | "cancel_transfer", id: string) => {
    setControlId(`${action}:${id}`);
    setError("");
    try {
      await invoke(action, { transferId: id });
    } catch (reason) {
      setError(String(reason));
    } finally {
      setControlId("");
    }
  };

  const retry = async (id: string) => {
    setRetryingId(id);
    setError("");
    try {
      await invoke("retry_transfer", { transferId: id });
      await load();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setRetryingId("");
    }
  };

  const filtered = records.filter(record => tab === "all" || record.direction === tab);
  const running = records.filter(record => record.status === "queued" || record.status === "running" || record.status === "paused").length;
  const hasFinished = records.some(record => record.status !== "queued" && record.status !== "running" && record.status !== "paused");

  return <PageFrame title="Transfers" toolbar={<button className="icon-button w-auto gap-2 px-3 disabled:cursor-not-allowed disabled:opacity-50" disabled={!hasFinished} onClick={() => void clearCompleted()}><Trash2 size={16} />Clear completed</button>}>
    <div className="mb-5 flex gap-6 border-b border-line text-sm">
      {([["all", "All"], ["upload", "Uploads"], ["download", "Downloads"], ["copy", "Copies"]] as const).map(([value, label]) => <button key={value} className={`pb-2 ${tab === value ? "border-b-2 border-blue-600 font-medium" : "text-slate-600 hover:text-ink"}`} onClick={() => setTab(value)}>{label}</button>)}
    </div>
    {error && <p className="mb-4 rounded-md bg-red-50 p-3 text-sm text-red-700">{error}</p>}
    {loading ? <div className="card p-8 text-center text-sm text-slate-600">Loading transfers...</div> : filtered.length === 0 ? <div className="card p-8 text-center text-sm text-slate-600">No transfers yet.</div> : <div className="overflow-auto"><table className="w-full min-w-[760px] text-sm"><thead><tr className="table-head"><th className="p-3">Name</th><th className="p-3">Direction</th><th className="p-3">Provider</th><th className="p-3">Progress</th><th className="p-3">Size</th><th className="p-3">Speed</th><th className="p-3">Status</th></tr></thead><tbody>{filtered.map(record => {
      const percent = record.total && record.total > 0 ? Math.min(100, Math.floor((record.transferred / record.total) * 100)) : null;
      return <tr className="table-row" key={record.id}>
        <td className="p-3"><span className="flex items-center gap-2"><span className={`flex h-7 w-7 items-center justify-center rounded-md ${record.direction === "upload" ? "bg-blue-50 text-blue-600" : record.direction === "copy" ? "bg-slate-100 text-slate-700" : "bg-emerald-50 text-emerald-600"}`}>{record.direction === "upload" ? <ArrowUp size={16} /> : record.direction === "copy" ? <Copy size={16} /> : <ArrowDown size={16} />}</span><span className="min-w-0"><span className="block truncate font-medium">{record.name}</span>{record.error && <span className={`block text-xs ${record.status === "interrupted" || record.status === "cancelled" ? "text-amber-700" : "text-red-600"}`}>{record.error}</span>}</span></span></td>
        <td className="p-3 text-xs">{record.direction === "upload" ? "Upload" : record.direction === "copy" ? "Copy" : "Download"}</td>
        <td className="p-3 text-xs">{record.provider}</td>
        <td className="p-3"><span className="flex items-center gap-2"><span className="h-1.5 w-16 overflow-hidden rounded bg-slate-200"><span className={`block h-full rounded ${record.status === "completed" ? "bg-emerald-500" : record.status === "error" ? "bg-red-500" : "bg-blue-500"} ${record.status === "running" && percent === null ? "animate-pulse" : ""}`} style={{ width: percent !== null ? `${percent}%` : "100%" }} /></span><small>{percent !== null ? `${percent}%` : record.status === "running" ? "..." : "-"}</small></span></td>
        <td className="p-3 text-xs">{record.total ? formatBytes(record.total) : record.transferred > 0 ? formatBytes(record.transferred) : "-"}</td>
        <td className="p-3 text-xs">{record.status === "running" && record.speed_bps ? `${formatBytes(record.speed_bps)}/s` : "-"}</td>
        <td className="p-3 text-xs"><span className={`rounded px-1.5 py-0.5 text-xs ${record.status === "completed" ? "bg-emerald-100 text-emerald-700" : record.status === "error" ? "bg-red-100 text-red-700" : record.status === "interrupted" || record.status === "paused" ? "bg-amber-100 text-amber-700" : record.status === "cancelled" ? "bg-slate-100 text-slate-600" : "bg-blue-100 text-blue-700"}`}>{record.status === "completed" ? "Completed" : record.status === "error" ? "Error" : record.status === "interrupted" ? "Interrupted" : record.status === "paused" ? "Paused" : record.status === "cancelled" ? "Cancelled" : record.status === "queued" ? "Queued" : "Running"}</span>{record.status === "running" ? <><button className="ml-2 rounded border border-line px-2 py-0.5 text-xs hover:bg-slate-50 disabled:opacity-50" disabled={controlId === `pause_transfer:${record.id}`} onClick={() => void control("pause_transfer", record.id)}>Pause</button><button className="ml-1 rounded border border-line px-2 py-0.5 text-xs text-red-600 hover:bg-red-50 disabled:opacity-50" disabled={controlId === `cancel_transfer:${record.id}`} onClick={() => void control("cancel_transfer", record.id)}>Cancel</button></> : null}{record.status === "paused" ? <><button className="ml-2 rounded border border-line px-2 py-0.5 text-xs hover:bg-slate-50 disabled:opacity-50" disabled={controlId === `resume_transfer:${record.id}`} onClick={() => void control("resume_transfer", record.id)}>Resume</button><button className="ml-1 rounded border border-line px-2 py-0.5 text-xs text-red-600 hover:bg-red-50 disabled:opacity-50" disabled={controlId === `cancel_transfer:${record.id}`} onClick={() => void control("cancel_transfer", record.id)}>Cancel</button></> : null}{record.status === "error" || record.status === "interrupted" || record.status === "cancelled" ? <button className="ml-2 rounded border border-line px-2 py-0.5 text-xs hover:bg-slate-50 disabled:opacity-50" disabled={retryingId === record.id} onClick={() => void retry(record.id)}>{retryingId === record.id ? "Retrying..." : "Retry"}</button> : null}</td>
      </tr>;
    })}</tbody></table></div>}
    <div className="mt-4 flex flex-wrap justify-between gap-2 border-t border-line pt-4 text-xs text-slate-600"><span className="flex gap-2"><HardDrive size={16} />Queue: {records.length} items • {running} active</span><span>Pause/resume works in-session; retry resumes from checkpoint when available</span></div>
  </PageFrame>;
}

function DesktopOverview({ onOpenAccounts }: { onOpenAccounts: () => void }) {
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [entries, setEntries] = useState<AccountQuota[]>([]);
  const [localRoot, setLocalRoot] = useState<LocalRootStatus | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [loaded, setLoaded] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setError("");
    try {
      const list = await invoke<Account[]>("list_google_accounts");
      setAccounts(list);
      setLocalRoot(await invoke<LocalRootStatus>("get_local_root_status").catch(() => null));
      const results = await Promise.all(list.map(async account => {
        try {
          const quota = await invoke<GoogleQuota>("get_google_storage_quota", { accountId: account.id });
          return { account, quota, error: "" };
        } catch (reason) {
          return { account, quota: null, error: String(reason) };
        }
      }));
      setEntries(results);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setLoading(false);
      setLoaded(true);
    }
  }, []);

  useEffect(() => {
    void load();
    const timer = window.setInterval(() => void load(), 60000);
    const onFocus = () => void load();
    window.addEventListener("focus", onFocus);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", onFocus);
    };
  }, [load]);

  return <PageFrame title="Overview" subtitle="Your storage, in one place." toolbar={<button className="icon-button" onClick={() => void load()} disabled={loading} title="Refresh"><RefreshCw size={17} className={loading ? "animate-spin" : ""} /></button>}>
    <div className="card p-4">
      <div className="mb-4 flex items-center justify-between gap-3">
        <div className="flex items-center gap-3 font-semibold"><span className="flex h-6 w-6 items-center justify-center rounded-full bg-yellow-400 text-xs font-bold text-white">G</span>Google Drive</div>
        {accounts.length > 0 && <span className="text-xs text-slate-600">{accounts.length} {accounts.length === 1 ? "account" : "accounts"}</span>}
      </div>
      {loading && !loaded ? <p className="text-sm text-slate-600">Loading storage...</p> : error ? <p className="rounded-md bg-red-50 p-2 text-xs text-red-700">{error}</p> : accounts.length === 0 ? <div><p className="text-sm text-slate-700">No account connected</p><button className="primary-button mt-3" onClick={onOpenAccounts}>Connect account</button></div> : <div className="grid gap-3 md:grid-cols-2">{entries.map(entry => <GoogleAccountRow key={entry.account.id} entry={entry} />)}</div>}
    </div>
    <div className="mt-3 grid grid-cols-1 gap-3 md:grid-cols-2">
      {[["Telegram", "T", "bg-sky-500"], ["Local", "L", "bg-slate-600"]].map(([name, letter, tone]) => <div className="card p-4" key={name}><div className="mb-4 flex items-center gap-3 font-semibold"><span className={`flex h-6 w-6 items-center justify-center rounded-full ${tone} text-xs font-bold text-white`}>{letter}</span>{name}</div>{name === "Local" && localRoot?.configured ? <><p className="text-sm text-emerald-600">Connected</p><p className="mt-1 break-all text-xs text-slate-600">{localRoot.path}</p></> : <p className="text-sm text-slate-600">No account connected</p>}</div>)}
    </div>
    <div className="mt-4 grid gap-3 lg:grid-cols-[1.35fr_1fr]">
      <section className="card p-4"><h2 className="font-semibold">Recent Activity</h2><p className="mt-4 text-sm text-slate-600">No recent activity yet.</p></section>
      <section className="card p-4"><h2 className="font-semibold">Transfer Summary</h2><p className="mt-4 text-sm text-slate-600">No transfers yet.</p></section>
    </div>
  </PageFrame>;
}

type LocalRootStatus = { configured: boolean; path: string | null };
type LocalEntry = { path: string; name: string; is_directory: boolean; size: number | null; modified_at: number | null };
type WebDavStatus = { running: boolean; url: string | null; token: string | null; port: number; mounts: string[]; warnings: string[] };

function DesktopFiles({ onOpenAccounts, onOpenSettings }: { onOpenAccounts: () => void; onOpenSettings: () => void }) {
  const [source, setSource] = useState<FileSource>("google");
  return source === "google"
    ? <GoogleFiles onOpenAccounts={onOpenAccounts} source={source} onSourceChange={setSource} />
    : <LocalFiles onOpenSettings={onOpenSettings} source={source} onSourceChange={setSource} />;
}

function LocalFiles({ onOpenSettings, source, onSourceChange }: { onOpenSettings: () => void; source: FileSource; onSourceChange: (source: FileSource) => void }) {
  const [localRoot, setLocalRoot] = useState<LocalRootStatus | null>(null);
  const [rootLoaded, setRootLoaded] = useState(false);
  const [folderPath, setFolderPath] = useState<{ path: string; name: string }[]>([]);
  const [entries, setEntries] = useState<LocalEntry[]>([]);
  const [selectedPath, setSelectedPath] = useState("");
  const [search, setSearch] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [loading, setLoading] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [newFolderOpen, setNewFolderOpen] = useState(false);
  const [newFolderName, setNewFolderName] = useState("");
  const [creatingFolder, setCreatingFolder] = useState(false);
  const [uploading, setUploading] = useState(false);
  const [downloading, setDownloading] = useState("");
  const [copying, setCopying] = useState("");
  const [previewLoading, setPreviewLoading] = useState("");
  const [preview, setPreview] = useState<{ url: string; mime: string; name: string } | null>(null);
  const [renameTarget, setRenameTarget] = useState<LocalEntry | null>(null);
  const [renameName, setRenameName] = useState("");
  const [renaming, setRenaming] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<LocalEntry | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [contextMenu, setContextMenu] = useState<{ x: number; y: number; entry: LocalEntry } | null>(null);

  const currentPath = folderPath.length > 0 ? folderPath[folderPath.length - 1].path : "";

  const load = useCallback(async (path: string) => {
    setLoading(true);
    setError("");
    try {
      const list = await invoke<LocalEntry[]>("list_local_folder", { path: path || null });
      setEntries(list);
      setSelectedPath("");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setLoading(false);
      setLoaded(true);
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    invoke<LocalRootStatus>("get_local_root_status").then(root => {
      if (cancelled) return;
      setLocalRoot(root);
      setRootLoaded(true);
      if (!root.configured) setLoaded(true);
    }).catch(reason => {
      if (cancelled) return;
      setError(String(reason));
      setRootLoaded(true);
      setLoaded(true);
    });
    return () => { cancelled = true; };
  }, []);

  useEffect(() => {
    if (!rootLoaded || !localRoot?.configured) return;
    void load(currentPath);
  }, [rootLoaded, localRoot?.configured, currentPath, load]);

  useEffect(() => {
    const close = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      if (contextMenu) setContextMenu(null);
      if (preview) setPreview(null);
      if (deleteTarget && !deleting) setDeleteTarget(null);
      if (renameTarget && !renaming) {
        setRenameTarget(null);
        setRenameName("");
      }
      if (newFolderOpen && !creatingFolder) {
        setNewFolderOpen(false);
        setNewFolderName("");
      }
    };
    window.addEventListener("keydown", close);
    return () => window.removeEventListener("keydown", close);
  }, [contextMenu, preview, deleteTarget, deleting, renameTarget, renaming, newFolderOpen, creatingFolder]);

  useEffect(() => () => { if (preview) URL.revokeObjectURL(preview.url); }, [preview]);

  const openFolder = (entry: LocalEntry) => {
    setFolderPath(prev => [...prev, { path: entry.path, name: entry.name }]);
    setSearch("");
    setSelectedPath("");
    setNotice("");
    setError("");
    setNewFolderOpen(false);
    setRenameTarget(null);
    setContextMenu(null);
  };

  const createFolder = async () => {
    if (!newFolderName.trim()) return;
    setCreatingFolder(true);
    setError("");
    setNotice("");
    try {
      await invoke("create_local_folder", { parentPath: currentPath, name: newFolderName.trim() });
      setNewFolderOpen(false);
      setNewFolderName("");
      setNotice("Folder created.");
      await load(currentPath);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setCreatingFolder(false);
    }
  };

  const uploadFile = async () => {
    setUploading(true);
    setError("");
    setNotice("");
    try {
      const uploaded = await invoke<LocalEntry | null>("upload_local_file", { parentPath: currentPath });
      if (uploaded) {
        setNotice(`Uploaded: ${uploaded.name}`);
        await load(currentPath);
      }
    } catch (reason) {
      setError(String(reason));
    } finally {
      setUploading(false);
    }
  };

  const downloadEntry = async (entry: LocalEntry) => {
    setDownloading(entry.path);
    setError("");
    setNotice("");
    try {
      const result = await invoke<{ file_name: string; size: number }>("download_local_file", { path: entry.path, name: entry.name });
      setNotice(`Downloaded: ${result.file_name} (${formatBytes(result.size)})`);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setDownloading("");
    }
  };

  const copyEntry = async (entry: LocalEntry) => {
    setCopying(entry.path);
    setError("");
    setNotice("");
    try {
      const copied = await invoke<LocalEntry>("copy_local_file", { path: entry.path });
      setNotice(`Copied: ${copied.name}`);
      await load(currentPath);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setCopying("");
    }
  };

  const openPreview = async (entry: LocalEntry) => {
    const mime = previewMimeByName(entry.name);
    if (!mime || entry.is_directory) return;
    setPreviewLoading(entry.path);
    setError("");
    setNotice("");
    try {
      const buffer = await invoke<ArrayBuffer>("preview_local_file", { path: entry.path, size: entry.size });
      const url = URL.createObjectURL(new Blob([buffer], { type: mime }));
      setPreview({ url, mime, name: entry.name });
    } catch (reason) {
      setError(String(reason));
    } finally {
      setPreviewLoading("");
    }
  };

  const renameEntry = async (entry: LocalEntry) => {
    if (!renameName.trim()) return;
    setRenaming(true);
    setError("");
    setNotice("");
    try {
      await invoke("rename_local_file", { path: entry.path, name: renameName.trim() });
      setRenameTarget(null);
      setRenameName("");
      setNotice("Renamed.");
      await load(currentPath);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setRenaming(false);
    }
  };

  const deleteEntry = async (entry: LocalEntry) => {
    setDeleting(true);
    setError("");
    setNotice("");
    try {
      await invoke("delete_local_file", { path: entry.path });
      setDeleteTarget(null);
      setSelectedPath("");
      setNotice(`Deleted permanently: ${entry.name}`);
      await load(currentPath);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setDeleting(false);
    }
  };

  const visibleEntries = entries.filter(entry => entry.name.toLowerCase().includes(search.toLowerCase()));
  const selected = entries.find(entry => entry.path === selectedPath) ?? null;
  const busy = uploading || downloading !== "" || copying !== "" || previewLoading !== "";
  const rootMissing = rootLoaded && localRoot !== null && !localRoot.configured;

  return <PageFrame title="Files" toolbar={<><label className="relative"><Search className="absolute left-3 top-2.5 h-4 w-4 text-slate-500" /><input value={search} onChange={event => setSearch(event.target.value)} aria-label="Search files" className="h-9 w-52 rounded-md border border-line bg-slate-50 pl-9 text-xs outline-none focus:border-blue-500" placeholder="Search files..." /></label><button className="icon-button" onClick={() => void load(currentPath)} title="Refresh" aria-label="Refresh files"><RefreshCw size={17} /></button><button className="icon-button w-auto gap-2 px-3 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy || !localRoot?.configured} onClick={() => { setNewFolderOpen(true); setNewFolderName(""); }}><Folder size={17} />New folder</button><button className="primary-button disabled:cursor-not-allowed disabled:bg-slate-400" disabled={busy || !localRoot?.configured} onClick={() => void uploadFile()}><Upload size={17} />{uploading ? "Uploading..." : "Upload"}</button></>}>
    <SourceTabs source={source} onChange={onSourceChange} />
    <div className="mb-7 flex flex-wrap items-center gap-2 text-sm">
      <button className="hover:text-blue-600" onClick={() => { setFolderPath([]); setSelectedPath(""); setSearch(""); }}>All files</button>
      <span>/</span>
      <b title={localRoot?.path ?? ""}>Local Storage</b>
      {folderPath.map((folder, index) => <span key={folder.path} className="flex items-center gap-2"><span>/</span>{index === folderPath.length - 1 ? <b>{folder.name}</b> : <button className="hover:text-blue-600" onClick={() => { setFolderPath(prev => prev.slice(0, index + 1)); setSelectedPath(""); }}>{folder.name}</button>}</span>)}
      {folderPath.length > 0 && <button className="icon-button" aria-label="Back to parent folder" title="Back" onClick={() => { setFolderPath(prev => prev.slice(0, -1)); setSelectedPath(""); setSearch(""); }}><ArrowLeft size={17} /></button>}
    </div>
    {newFolderOpen && <form className="mb-4 flex flex-wrap items-center gap-2" onSubmit={event => { event.preventDefault(); void createFolder(); }}><input autoFocus value={newFolderName} onChange={event => setNewFolderName(event.target.value)} maxLength={255} aria-label="Folder name" className="h-9 w-64 rounded-md border border-line px-3 text-sm outline-none focus:border-blue-500" placeholder="Folder name" /><button type="submit" className="primary-button disabled:bg-slate-400" disabled={creatingFolder || !newFolderName.trim()}>{creatingFolder ? "Creating..." : "Create"}</button><button type="button" className="rounded-md border border-line px-3 py-2 text-sm hover:bg-slate-50" onClick={() => { setNewFolderOpen(false); setNewFolderName(""); }}>Cancel</button></form>}
    {error && <p className="mb-4 rounded-md bg-red-50 p-3 text-sm text-red-700">{error}</p>}
    {notice && <p className="mb-4 rounded-md bg-emerald-50 p-3 text-sm text-emerald-700">{notice}</p>}
    {rootMissing ? <div className="card flex flex-col items-center gap-3 p-10 text-center"><FolderOpen className="h-10 w-10 text-slate-500" /><div><h2 className="font-semibold">No local storage root configured</h2><p className="mt-1 text-sm text-slate-600">Connect a local folder in Settings to browse and manage local files.</p></div><button className="primary-button" onClick={onOpenSettings}>Open Settings</button></div> : <div className="grid min-h-[430px] grid-cols-1 lg:grid-cols-[1fr_200px]">
      <div className="overflow-auto">
        <table className="w-full min-w-[620px] text-sm">
          <thead><tr className="table-head"><th className="p-3">Name</th><th className="p-3">Location</th><th className="p-3">Size</th><th className="p-3">Modified</th></tr></thead>
          <tbody>
            {visibleEntries.map(entry => {
              const RowIcon = entry.is_directory ? Folder : File;
              return <tr className={`table-row cursor-pointer ${selectedPath === entry.path ? "bg-blue-100" : ""}`} key={entry.path} onContextMenu={event => { event.preventDefault(); setSelectedPath(entry.path); setContextMenu({ x: Math.min(event.clientX, window.innerWidth - 190), y: Math.min(event.clientY, window.innerHeight - 140), entry }); }} onClick={() => { if (entry.is_directory) openFolder(entry); else setSelectedPath(entry.path); }}>
                <td className="p-3"><span className="flex items-center gap-3"><RowIcon className={`h-4 w-4 ${entry.is_directory ? "text-amber-400" : "text-blue-500"}`} />{entry.name}</span></td>
                <td className="p-3 text-xs">Local</td>
                <td className="p-3 text-xs">{entry.is_directory ? "-" : formatBytes(entry.size)}</td>
                <td className="p-3 text-xs">{formatEpoch(entry.modified_at)}</td>
              </tr>;
            })}
            {loading && entries.length === 0 && Array.from({ length: 4 }).map((_, index) => <tr key={`skeleton-${index}`} className="table-row"><td className="p-3" colSpan={4}><div className="h-4 animate-pulse rounded bg-slate-100" /></td></tr>)}
            {loading && entries.length > 0 && <tr><td className="p-3 text-xs text-slate-600" colSpan={4}>Loading files...</td></tr>}
            {loaded && !loading && visibleEntries.length === 0 && <tr><td className="p-3 text-xs text-slate-600" colSpan={4}>No files found.</td></tr>}
          </tbody>
        </table>
      </div>
      <aside className="border-l border-line p-3">
        {selected ? <>
          <div className="flex h-28 flex-col items-center justify-center rounded-lg border border-line bg-slate-50">{selected.is_directory ? <Folder className="h-12 w-12 fill-blue-400 text-blue-500" /> : <File className="h-12 w-12 text-blue-500" />}<b className="mt-2 break-all text-center text-sm">{selected.name}</b><span className="text-xs text-slate-600">{selected.is_directory ? "Folder" : "File"}</span></div>
          <dl className="mt-4 space-y-3 text-xs"><div><dt className="font-semibold">Location</dt><dd>Local</dd></div><div><dt className="font-semibold">Modified</dt><dd>{formatEpoch(selected.modified_at)}</dd></div><div><dt className="font-semibold">Size</dt><dd>{selected.is_directory ? "-" : formatBytes(selected.size)}</dd></div></dl>
          {!selected.is_directory && previewMimeByName(selected.name) && <button type="button" className="mt-4 flex w-full items-center justify-center gap-2 rounded-md border border-line px-3 py-2 text-sm hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => void openPreview(selected)}><Eye size={16} />{previewLoading === selected.path ? "Loading preview..." : "Preview"}</button>}
          {!selected.is_directory && <button type="button" className="primary-button mt-4 w-full disabled:cursor-not-allowed disabled:bg-slate-400" disabled={busy} onClick={() => void downloadEntry(selected)}><Download size={16} />{downloading === selected.path ? "Downloading..." : "Download"}</button>}
          {!selected.is_directory && <button type="button" className="mt-2 flex w-full items-center justify-center gap-2 rounded-md border border-line px-3 py-2 text-sm hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => void copyEntry(selected)}><Copy size={16} />{copying === selected.path ? "Copying..." : "Duplicate"}</button>}
          <div className="mt-3 flex gap-2"><button type="button" className="flex flex-1 items-center justify-center gap-1.5 rounded-md border border-line px-2 py-1.5 text-xs hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => { setRenameTarget(selected); setRenameName(selected.name); }}><Pencil size={14} />Rename</button><button type="button" className="flex flex-1 items-center justify-center gap-1.5 rounded-md border border-line px-2 py-1.5 text-xs text-red-600 hover:bg-red-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => setDeleteTarget(selected)}><Trash2 size={14} />Delete</button></div>
        </> : <p className="p-3 text-xs text-slate-600">Select a file or folder to view details.</p>}
      </aside>
    </div>}
    {contextMenu && <>
      <div className="fixed inset-0 z-40" onClick={() => setContextMenu(null)} onContextMenu={event => { event.preventDefault(); setContextMenu(null); }} />
      <div className="fixed z-50 w-44 rounded-md border border-line bg-white py-1 text-sm shadow-lg" style={{ left: contextMenu.x, top: contextMenu.y }} onContextMenu={event => event.preventDefault()}>
        {!contextMenu.entry.is_directory && previewMimeByName(contextMenu.entry.name) && <button type="button" className="flex w-full items-center gap-2 px-3 py-2 text-left hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => { const entry = contextMenu.entry; setContextMenu(null); void openPreview(entry); }}><Eye size={15} />Preview</button>}
        {!contextMenu.entry.is_directory && <button type="button" className="flex w-full items-center gap-2 px-3 py-2 text-left hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => { const entry = contextMenu.entry; setContextMenu(null); void downloadEntry(entry); }}><Download size={15} />Download</button>}
        {!contextMenu.entry.is_directory && <button type="button" className="flex w-full items-center gap-2 px-3 py-2 text-left hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => { const entry = contextMenu.entry; setContextMenu(null); void copyEntry(entry); }}><Copy size={15} />Duplicate</button>}
        <button type="button" className="flex w-full items-center gap-2 px-3 py-2 text-left hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => { const entry = contextMenu.entry; setContextMenu(null); setRenameTarget(entry); setRenameName(entry.name); }}><Pencil size={15} />Rename</button>
        <button type="button" className="flex w-full items-center gap-2 px-3 py-2 text-left text-red-600 hover:bg-red-50 disabled:cursor-not-allowed disabled:opacity-50" disabled={busy} onClick={() => { const entry = contextMenu.entry; setContextMenu(null); setDeleteTarget(entry); }}><Trash2 size={15} />Delete</button>
      </div>
    </>}
    {renameTarget && <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/40 p-4" role="dialog" aria-modal="true" aria-labelledby="local-rename-title">
      <form className="w-full max-w-md rounded-lg bg-white p-5 shadow-xl" onSubmit={event => { event.preventDefault(); void renameEntry(renameTarget); }}>
        <h2 id="local-rename-title" className="font-semibold">Rename {renameTarget.is_directory ? "folder" : "file"}</h2>
        <input autoFocus value={renameName} onChange={event => setRenameName(event.target.value)} maxLength={255} aria-label="New name" className="mt-4 h-9 w-full rounded-md border border-line px-3 text-sm outline-none focus:border-blue-500" placeholder="New name" />
        <div className="mt-5 flex justify-end gap-2">
          <button type="button" className="rounded-md border border-line px-3 py-2 text-sm hover:bg-slate-50 disabled:opacity-50" disabled={renaming} onClick={() => { setRenameTarget(null); setRenameName(""); }}>Cancel</button>
          <button type="submit" className="primary-button disabled:bg-slate-400" disabled={renaming || !renameName.trim()}>{renaming ? "Saving..." : "Rename"}</button>
        </div>
      </form>
    </div>}
    {preview && <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/70 p-4" role="dialog" aria-modal="true" aria-label={`Preview ${preview.name}`} onClick={() => setPreview(null)}>
      <div className="flex max-h-[90vh] w-full max-w-4xl flex-col rounded-lg bg-white shadow-xl" onClick={event => event.stopPropagation()}>
        <div className="flex items-center justify-between gap-3 border-b border-line p-3">
          <b className="truncate text-sm">{preview.name}</b>
          <button type="button" className="icon-button" aria-label="Close preview" onClick={() => setPreview(null)}><X size={17} /></button>
        </div>
        <div className="flex flex-1 items-center justify-center overflow-auto bg-slate-950 p-3">
          {preview.mime.startsWith("image/") ? <img src={preview.url} alt={preview.name} className="max-h-[75vh] max-w-full object-contain" /> : <video src={preview.url} controls className="max-h-[75vh] max-w-full" />}
        </div>
      </div>
    </div>}
    {deleteTarget && <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/40 p-4" role="dialog" aria-modal="true" aria-labelledby="local-delete-title">
      <div className="w-full max-w-md rounded-lg bg-white p-5 shadow-xl">
        <div className="flex items-center gap-3"><Trash2 className="h-5 w-5 text-red-600" /><h2 id="local-delete-title" className="font-semibold">Delete permanently?</h2></div>
        <p className="mt-3 text-sm text-slate-700">{deleteTarget.is_directory ? "Delete folder" : "Delete file"} <b className="break-all">{deleteTarget.name}</b> from local disk? {deleteTarget.is_directory ? "The folder and all of its contents will be removed. " : ""}This cannot be undone.</p>
        <div className="mt-5 flex justify-end gap-2">
          <button type="button" className="rounded-md border border-line px-3 py-2 text-sm hover:bg-slate-50 disabled:opacity-50" disabled={deleting} onClick={() => setDeleteTarget(null)}>Cancel</button>
          <button type="button" className="inline-flex items-center gap-2 rounded-md bg-red-600 px-3 py-2 text-sm font-medium text-white hover:bg-red-700 disabled:bg-red-300" disabled={deleting} onClick={() => void deleteEntry(deleteTarget)}><Trash2 size={16} />{deleting ? "Deleting..." : "Delete permanently"}</button>
        </div>
      </div>
    </div>}
  </PageFrame>;
}

function SettingsPage() {
  const [localRoot, setLocalRoot] = useState<LocalRootStatus>({ configured: false, path: null });
  const [path, setPath] = useState("");
  const [webdav, setWebdav] = useState<WebDavStatus>({ running: false, url: null, token: null, port: 4918, mounts: [], warnings: [] });
  const [port, setPort] = useState("4918");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [picking, setPicking] = useState(false);
  const [saving, setSaving] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [removeConfirm, setRemoveConfirm] = useState(false);
  const [starting, setStarting] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [rotating, setRotating] = useState(false);
  const [showToken, setShowToken] = useState(false);
  const tokenRef = useRef<HTMLInputElement>(null);

  const refreshWebdav = async () => {
    setWebdav(await invoke<WebDavStatus>("get_webdav_status"));
  };

  const load = useCallback(async () => {
    if (!isTauri) return;
    try {
      const [root, dav] = await Promise.all([
        invoke<LocalRootStatus>("get_local_root_status"),
        invoke<WebDavStatus>("get_webdav_status")
      ]);
      setLocalRoot(root);
      setPath(root.path ?? "");
      setWebdav(dav);
      setPort(String(dav.port));
    } catch (reason) {
      setError(String(reason));
    }
  }, []);

  useEffect(() => { void load(); }, [load]);

  const pickFolder = async () => {
    setPicking(true);
    setError("");
    setNotice("");
    try {
      const picked = await invoke<string | null>("pick_local_root_folder");
      if (picked) setPath(picked);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setPicking(false);
    }
  };

  const saveRoot = async () => {
    if (!path.trim()) return;
    setSaving(true);
    setError("");
    setNotice("");
    try {
      const root = await invoke<LocalRootStatus>("set_local_root", { path });
      setLocalRoot(root);
      setPath(root.path ?? "");
      await refreshWebdav();
      setNotice("Local root saved. Start WebDAV again to apply it.");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setSaving(false);
    }
  };

  const removeRoot = async () => {
    setRemoving(true);
    setError("");
    setNotice("");
    try {
      const root = await invoke<LocalRootStatus>("remove_local_root");
      setLocalRoot(root);
      setPath("");
      setRemoveConfirm(false);
      await refreshWebdav();
      setNotice("Local root removed. Files in the folder were not deleted.");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setRemoving(false);
    }
  };

  const startServer = async () => {
    const parsed = Number(port);
    if (!Number.isInteger(parsed) || parsed < 1 || parsed > 65535) {
      setError("Port must be an integer between 1 and 65535.");
      return;
    }
    setStarting(true);
    setError("");
    setNotice("");
    try {
      const status = await invoke<WebDavStatus>("start_webdav", { port: parsed });
      setWebdav(status);
      setPort(String(status.port));
      setShowToken(false);
      setNotice(status.warnings.length > 0 ? "WebDAV started with warnings." : "WebDAV server started.");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setStarting(false);
    }
  };

  const stopServer = async () => {
    setStopping(true);
    setError("");
    setNotice("");
    try {
      const status = await invoke<WebDavStatus>("stop_webdav");
      setWebdav(status);
      setShowToken(false);
      setNotice("WebDAV server stopped.");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setStopping(false);
    }
  };

  const rotateToken = async () => {
    setRotating(true);
    setError("");
    setNotice("");
    try {
      const status = await invoke<WebDavStatus>("rotate_webdav_token");
      setWebdav(status);
      setShowToken(true);
      setNotice("Bearer token rotated. Update connected WebDAV clients.");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setRotating(false);
    }
  };

  const copyToken = async () => {
    if (!webdav.token) return;
    try {
      await navigator.clipboard.writeText(webdav.token);
      setNotice("Bearer token copied.");
    } catch {
      tokenRef.current?.select();
      if (document.execCommand("copy")) setNotice("Bearer token copied.");
      else setError("Could not copy token. Select it manually.");
    }
  };

  return <PageFrame title="Settings" subtitle="Local storage and loopback WebDAV access.">
    {!isTauri && <div className="card max-w-3xl p-5 text-sm text-slate-600">Local root and WebDAV settings are available in the Tauri desktop app.</div>}
    {isTauri && <>
      {error && <p className="mb-4 max-w-3xl rounded-md bg-red-50 p-3 text-sm text-red-700">{error}</p>}
      {notice && <p className="mb-4 max-w-3xl rounded-md bg-emerald-50 p-3 text-sm text-emerald-700">{notice}</p>}
      <section className="card max-w-3xl p-5">
        <div className="flex flex-wrap items-center gap-3">
          <span className="flex h-10 w-10 items-center justify-center rounded-full bg-slate-100 text-slate-700"><FolderOpen size={19} /></span>
          <div className="mr-auto"><h2 className="font-semibold">Local Storage</h2><p className="text-sm text-slate-600">Choose the folder Dock Drive can access through local storage and WebDAV.</p></div>
          <span className={`text-xs ${localRoot.configured ? "text-emerald-600" : "text-slate-500"}`}>{localRoot.configured ? "Connected" : "Not configured"}</span>
        </div>
        {localRoot.configured && localRoot.path && <p className="mt-3 break-all rounded-md bg-slate-50 p-2 text-xs text-slate-700">Root: {localRoot.path}</p>}
        <div className="mt-4 flex flex-wrap gap-2">
          <input value={path} onChange={event => setPath(event.target.value)} aria-label="Local storage folder" placeholder="C:\\Users\\you\\DockDrive" className="h-9 min-w-[240px] flex-1 rounded-md border border-line px-3 text-sm outline-none focus:border-blue-500" />
          <button type="button" className="icon-button w-auto gap-2 px-3 disabled:opacity-50" disabled={picking || saving || removing} onClick={() => void pickFolder()}><FolderOpen size={16} />{picking ? "Opening..." : "Browse"}</button>
          <button type="button" className="primary-button disabled:bg-slate-400" disabled={saving || removing || !path.trim()} onClick={() => void saveRoot()}>{saving ? "Saving..." : localRoot.configured ? "Change root" : "Save root"}</button>
        </div>
        {localRoot.configured && <div className="mt-4 flex flex-wrap items-center gap-2 border-t border-line pt-3">
          {!removeConfirm ? <button type="button" className="rounded-md border border-line px-3 py-1.5 text-sm text-red-600 hover:bg-red-50" onClick={() => setRemoveConfirm(true)}>Disconnect local root</button> : <>
            <span className="text-sm text-slate-700">Remove this local root from Dock Drive? Files in the folder will not be deleted.</span>
            <button type="button" className="rounded-md border border-line px-3 py-1.5 text-sm hover:bg-slate-50 disabled:opacity-50" disabled={removing} onClick={() => setRemoveConfirm(false)}>Cancel</button>
            <button type="button" className="rounded-md bg-red-600 px-3 py-1.5 text-sm text-white hover:bg-red-700 disabled:bg-red-300" disabled={removing} onClick={() => void removeRoot()}>{removing ? "Removing..." : "Remove root"}</button>
          </>}
        </div>}
      </section>
      <section className="card mt-4 max-w-3xl p-5">
        <div className="flex flex-wrap items-center gap-3">
          <span className="flex h-10 w-10 items-center justify-center rounded-full bg-blue-50 text-blue-600"><Server size={19} /></span>
          <div className="mr-auto"><h2 className="font-semibold">WebDAV Server</h2><p className="text-sm text-slate-600">Authenticated loopback endpoint exposing mounted storage roots. Bind address is always 127.0.0.1.</p></div>
          <span className={`flex items-center gap-1.5 text-xs ${webdav.running ? "text-emerald-600" : "text-slate-500"}`}><span className={`h-2 w-2 rounded-full ${webdav.running ? "bg-emerald-500" : "bg-slate-300"}`} />{webdav.running ? "Running" : "Stopped"}</span>
        </div>
        {!webdav.running ? <div className="mt-4 flex flex-wrap items-end gap-2">
          <label className="text-xs font-medium text-slate-700">Loopback port<input type="number" min={1} max={65535} value={port} onChange={event => setPort(event.target.value)} className="mt-1 block h-9 w-28 rounded-md border border-line px-3 text-sm outline-none focus:border-blue-500" /></label>
          <button type="button" className="primary-button disabled:cursor-not-allowed disabled:bg-slate-400" disabled={starting || stopping} onClick={() => void startServer()}><Play size={16} />{starting ? "Starting..." : "Start server"}</button>
          <p className="w-full text-xs text-slate-600">Start requires a configured local root or connected Google Drive account.</p>
        </div> : <>
          <dl className="mt-4 space-y-3 text-sm">
            <div><dt className="mb-1 text-xs font-semibold text-slate-700">Endpoint</dt><dd><input readOnly value={webdav.url ?? ""} aria-label="WebDAV endpoint" className="h-9 w-full rounded-md border border-line bg-slate-50 px-3 font-mono text-xs" /></dd></div>
            <div><dt className="mb-1 text-xs font-semibold text-slate-700">Bearer token</dt><dd className="flex flex-wrap gap-2">
              <input ref={tokenRef} readOnly type={showToken ? "text" : "password"} value={webdav.token ?? ""} aria-label="WebDAV bearer token" className="h-9 min-w-[240px] flex-1 rounded-md border border-line bg-slate-50 px-3 font-mono text-xs" />
              <button type="button" className="icon-button w-auto gap-2 px-3" onClick={() => setShowToken(prev => !prev)}><Eye size={16} />{showToken ? "Hide" : "Show"}</button>
              <button type="button" className="icon-button w-auto gap-2 px-3" onClick={() => void copyToken()}><Copy size={16} />Copy</button>
            </dd></div>
          </dl>
          {webdav.mounts.length > 0 && <div className="mt-4"><p className="mb-2 text-xs font-semibold text-slate-700">Mounted roots</p><div className="flex flex-wrap gap-2">{webdav.mounts.map(mount => <span key={mount} className="rounded bg-blue-50 px-2 py-1 font-mono text-xs text-blue-700">/{mount}</span>)}</div></div>}
          {webdav.warnings.length > 0 && <ul className="mt-4 space-y-1 rounded-md bg-amber-50 p-3 text-xs text-amber-800">{webdav.warnings.map(warning => <li key={warning}>{warning}</li>)}</ul>}
          <div className="mt-4 flex flex-wrap gap-2 border-t border-line pt-3">
            <button type="button" className="rounded-md border border-line px-3 py-1.5 text-sm hover:bg-slate-50 disabled:opacity-50" disabled={rotating || stopping} onClick={() => void rotateToken()}><RefreshCw size={15} className="mr-1.5 inline" />{rotating ? "Rotating..." : "Rotate token"}</button>
            <button type="button" className="rounded-md border border-line px-3 py-1.5 text-sm text-red-600 hover:bg-red-50 disabled:opacity-50" disabled={stopping || rotating} onClick={() => void stopServer()}><X size={15} className="mr-1.5 inline" />{stopping ? "Stopping..." : "Stop server"}</button>
          </div>
          <p className="mt-3 text-xs text-slate-600">Use the token in the Authorization: Bearer header. Tokens are session-only and change when the server restarts or the token is rotated. Do not put the token in a URL.</p>
        </>}
      </section>
    </>}
  </PageFrame>;
}

function PageFrame({ title, subtitle, toolbar, children }: { title: string; subtitle?: string; toolbar?: React.ReactNode; children: React.ReactNode }) { return <main className="flex min-w-0 flex-1 flex-col"><header className="flex min-h-20 items-center justify-between gap-3 border-b border-line px-5"><div><h1 className="text-2xl font-bold tracking-tight">{title}</h1>{subtitle && <p className="mt-1 text-sm text-slate-700">{subtitle}</p>}</div>{toolbar && <div className="flex flex-wrap items-center justify-end gap-2">{toolbar}</div>}</header><div className="min-w-0 p-5">{children}</div></main>; }

export function App() { const [page, setPage] = useState<Page>("Overview"); return <div className="flex min-h-screen bg-white"><Sidebar page={page} setPage={setPage} />{page === "Overview" && (isTauri ? <DesktopOverview onOpenAccounts={() => setPage("Accounts")} /> : <Overview />)}{page === "Files" && (isTauri ? <DesktopFiles onOpenAccounts={() => setPage("Accounts")} onOpenSettings={() => setPage("Settings")} /> : <Files />)}{page === "Transfers" && (isTauri ? <DesktopTransfers /> : <Transfers />)}{page === "Sync" && <Sync />}{page === "Accounts" && <Accounts />}{page === "Settings" && <SettingsPage />}</div>; }
