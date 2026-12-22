// 状态 → 中文状态词 + 一句人话（对齐 DESIGN.md §4.5）
// 铁律：任何地方都不许只有颜色；出错必须带具体原因。

/** 本机服务的状态（这台电脑上的东西） */
export type ServiceStatus =
  | "stopped"
  | "starting"
  | "running"
  | "not_listening"
  | "failed";

/** 发布隧道的状态（本机服务 → 云端服务器） */
export type TunnelStatus =
  | "running"
  | "connecting"
  | "disconnected"
  | "error"
  | "paused";

export interface StatusMeta {
  /** 状态词（圆点旁的中文） */
  word: string;
  /** 一句人话（列表第二行 / 详情页） */
  sentence: string;
  /** 卡片上的主动作按钮文案；无动作则不显示 */
  action?: string;
  /** 主动作是否是"坏状态修复"（用主按钮样式） */
  actionPrimary?: boolean;
}

export const SERVICE_STATUS_META: Record<ServiceStatus, StatusMeta> = {
  stopped: {
    word: "未启动",
    sentence: "程序没在跑",
  },
  starting: {
    word: "启动中",
    sentence: "正在检查端口",
  },
  running: {
    word: "运行中",
    sentence: "程序在跑，端口正常",
  },
  not_listening: {
    word: "端口未监听",
    sentence: "程序在跑，但端口连不上",
  },
  failed: {
    word: "启动失败",
    sentence: "启动失败，已停止重试",
  },
};

/** 无端口常驻进程的状态词：只看程序是否存活，不涉及端口监听 */
export function serviceStatusMeta(
  status: ServiceStatus,
  processOnly?: boolean,
): StatusMeta {
  if (!processOnly) return SERVICE_STATUS_META[status];
  if (status === "not_listening") {
    return { word: "程序未运行", sentence: "常驻程序没在跑" };
  }
  if (status === "starting") {
    return { word: "启动中", sentence: "正在启动程序" };
  }
  if (status === "running") {
    return { word: "运行中", sentence: "程序在运行" };
  }
  return SERVICE_STATUS_META[status];
}

export const TUNNEL_STATUS_META: Record<TunnelStatus, StatusMeta> = {
  running: {
    word: "发布中",
    sentence: "隧道已连通",
    action: "暂停",
  },
  connecting: {
    word: "连接中",
    sentence: "正在连接云端",
  },
  disconnected: {
    word: "重连中",
    sentence: "连不上云端，会自动重试",
  },
  error: {
    word: "发布失败",
    sentence: "发布失败，看日志",
  },
  paused: {
    word: "已暂停",
    sentence: "已暂停，别人打不开",
    action: "开始发布",
  },
};

/** 体检（doctor）每一步的结果。D0 裁决在三值上追加 warn，状态词 + 图标都不许只靠颜色。 */
export type DoctorStatus = "pass" | "warn" | "fail" | "skip";

export interface DoctorStatusMeta {
  /** 状态词（行内和图标一起显示） */
  word: string;
  /** 图标（配合状态词，不只靠颜色） */
  icon: string;
  /** 颜色语义 */
  tone: "ok" | "warn" | "error" | "muted";
}

export const DOCTOR_STATUS_META: Record<DoctorStatus, DoctorStatusMeta> = {
  pass: { word: "通过", icon: "✓", tone: "ok" },
  warn: { word: "注意", icon: "!", tone: "warn" },
  fail: { word: "未通过", icon: "✕", tone: "error" },
  skip: { word: "跳过", icon: "–", tone: "muted" },
};

/** 云端环境识别（D3 §3）：面板 / 网站服务的固定中文说法。 */
export type ServerPanelKind = "bt" | "xp" | "none" | "unknown";
export type ServerWebKind = "nginx" | "apache" | "both" | "none" | "unknown";
