// 访问保护状态（隧道卡片上用）：
// - 网址节点里的门锁徽标：有保护就锁着，没保护就开着并标红；
// - 待核对 / 核对失败：徽标后面多一个「核对」入口，核对完就消失（不再常驻一行字）；
// - 漂移黄条：云端配置和设置对不上时给「打开云端配置 / 暂时不管」；
// - HTTPS 红黄灯：从检查结果的 protectionCheck.extra 读（D3 §4）。

import { useEffect, useState, type ReactNode } from "react";

import {
  checkTunnelAccess,
  checkTunnelCloud,
  type AccessCheck,
  type CloudCheckResult,
  type ProtectionCheck,
  type TunnelView,
} from "../api";
import { errorText } from "../store/commands";

type CheckState =
  | { phase: "idle" }
  | { phase: "loading" }
  | { phase: "done"; actual: AccessCheck; cloud: CloudCheckResult | null; at: number }
  | { phase: "error"; message: string };

/** 把 access 数组拆成两个开关，空数组/缺失 = 都没开。 */
export function accessFlags(access?: string[] | null): {
  password: boolean;
  ip: boolean;
} {
  const list = access ?? [];
  return { password: list.includes("password"), ip: list.includes("ip") };
}

/** 把 accessDetail / 云端 allowIps 里的 IP 拆出来（中英文逗号、空格都算分隔）。 */
function splitIps(detail?: string | null): string[] {
  if (!detail) return [];
  return detail.split(/[,，\s]+/).filter(Boolean);
}

/** 数一下 accessDetail 里填了几个 IP。 */
function countIps(detail?: string | null): number {
  return splitIps(detail).length;
}

/** 当前设置的完整说法（弹层 / 提示用）：两者都开 / 只有密码 / 只有 IP / 无保护 */
export function protectionSummary(t: TunnelView): {
  tone: "ok" | "warn";
  label: string;
} {
  const { password, ip } = accessFlags(t.access);
  if (password && ip) {
    return {
      tone: t.hasPassword ? "ok" : "warn",
      label: t.hasPassword ? "密码 + IP 白名单" : "密码 + IP 白名单（尚未设置密码）",
    };
  }
  if (password) {
    return t.hasPassword
      ? { tone: "ok", label: `已加密（用户名 ${t.accessUser ?? "shangxian"}）` }
      : { tone: "warn", label: "已启用密码保护，但尚未设置密码" };
  }
  if (ip) {
    const n = countIps(t.accessDetail);
    return n > 0
      ? { tone: "ok", label: `仅白名单 IP（${n} 个）` }
      : { tone: "warn", label: "仅白名单 IP（尚未填写 IP）" };
  }
  return { tone: "warn", label: "无访问保护" };
}

/**
 * 网址节点里那一枚门锁的说法：只留最短的名词，够看清「有没有锁、锁了几样」。
 * 长句子留给弹层和鼠标提示，卡片上不写。
 */
export function lockLabel(t: TunnelView): {
  tone: "ok" | "warn" | "danger";
  label: string;
} {
  const { password, ip } = accessFlags(t.access);
  const ipCount = countIps(t.accessDetail);
  if (password && ip) {
    if (!t.hasPassword) return { tone: "warn", label: `密码没设 · 白名单 ${ipCount} 个` };
    return { tone: "ok", label: `密码 + 白名单 ${ipCount} 个` };
  }
  if (password) {
    return t.hasPassword
      ? { tone: "ok", label: "密码" }
      : { tone: "warn", label: "密码没设" };
  }
  if (ip) {
    return ipCount > 0
      ? { tone: "ok", label: `白名单 ${ipCount} 个` }
      : { tone: "warn", label: "白名单没填" };
  }
  return { tone: "danger", label: "谁都能进" };
}

/** 待核对 = 没查过 / unknown / 上次核对超过 24 小时（和旧「访问保护」页口径一致） */
export function protectionPending(t: TunnelView): boolean {
  const p = t.protectionCheck;
  if (!p || p.status === "unknown") return true;
  if (p.status !== "ok") return false;
  if (typeof p.ts !== "number") return true;
  return Date.now() - p.ts > FRESH_MS;
}

/** 云端实际保护的说法（云端检查结果里用）。 */
export function cloudLabel(c: AccessCheck): string {
  if (c.passwordOn && c.ipOn) return "密码 + IP 白名单";
  if (c.passwordOn) return "已加密";
  if (c.ipOn) return `仅白名单 IP（${c.allowIps.length} 个）`;
  return "无访问保护";
}

/**
 * 把「检查云端」的结果和当前设置比一比，给出一句结论。
 * confFound=false 或和设置对不上 → warn；对得上 → ok。
 */
export function cloudCheck(
  t: TunnelView,
  c: AccessCheck,
): { tone: "ok" | "warn"; text: string; hint?: string; htpasswdMissing: boolean } {
  const { password, ip } = accessFlags(t.access);
  const htpasswdMissing = c.passwordOn && !c.htpasswdExists;
  if (!c.confFound) {
    return {
      tone: "warn",
      text: "云端未找到站点配置",
      hint: "可能尚未在面板中建站；建站后再检查一次",
      htpasswdMissing,
    };
  }
  const sameFlags = password === c.passwordOn && ip === c.ipOn;
  // 两边都开着 IP 白名单时，顺便看名单内容是不是同一批。
  // 先各自去重再比：设置里重复填同一个 IP 不该被判成「不一致」。
  const cloudIps = [...new Set(c.allowIps.map((s) => s.trim()).filter(Boolean))].sort();
  const settingIps = [...new Set(splitIps(t.accessDetail))].sort();
  // ip 关掉时不参与名单对比；开着时两边都必须有内容，且集合完全相等才算一致。
  // 云端 allowIps 为空（只有 deny all）判不一致：那等于所有人都进不去。
  const sameIps =
    !ip ||
    (settingIps.length > 0 &&
      cloudIps.length > 0 &&
      settingIps.join(",") === cloudIps.join(","));
  const same = sameFlags && sameIps;
  return {
    tone: same ? "ok" : "warn",
    text: same ? `云端已生效：${cloudLabel(c)}` : `云端实际是：${cloudLabel(c)}`,
    hint: same ? undefined : "设置尚未生效，请重新复制云端配置并粘贴到面板",
    htpasswdMissing,
  };
}

// ---------- 本地「我已知晓」记录（ui.dismissed） ----------

interface Dismissed {
  [key: string]: number;
}

function readDismissed(): Dismissed {
  try {
    const raw = localStorage.getItem("ui.dismissed");
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    return parsed && typeof parsed === "object" ? (parsed as Dismissed) : {};
  } catch {
    return {};
  }
}

function isDismissed(key: string, ttlMs: number): boolean {
  const at = readDismissed()[key];
  return typeof at === "number" && Date.now() - at < ttlMs;
}

function dismiss(key: string): void {
  try {
    const all = readDismissed();
    all[key] = Date.now();
    localStorage.setItem("ui.dismissed", JSON.stringify(all));
  } catch {
    // 记不住就这次会话里不显示
  }
}

const HTTPS_DISMISS_MS = 24 * 60 * 60 * 1000;
const FRESH_MS = 24 * 60 * 60 * 1000;

// ---------- protectionCheck.extra 里的 HTTPS / warnings ----------

export interface ExtraHttps {
  enabled?: boolean;
  certDays?: number | null;
  /** 证书是否真的过期（按到期时间精确判断；旧缓存没有这个字段） */
  certExpired?: boolean | null;
  redirect80?: boolean;
}

export function readExtra(check?: ProtectionCheck | null): {
  https: ExtraHttps | null;
  warnings: string[];
} {
  const extra = check?.extra;
  if (!extra || typeof extra !== "object") return { https: null, warnings: [] };
  const obj = extra as Record<string, unknown>;
  const rawHttps = obj.https;
  const https =
    rawHttps && typeof rawHttps === "object" ? (rawHttps as ExtraHttps) : null;
  const warnings = Array.isArray(obj.warnings)
    ? obj.warnings.filter((w): w is string => typeof w === "string")
    : [];
  // 注：nginx 不支持 bcrypt（只能用 apr1）属于「整台服务器」的事实，不是单条隧道的问题。
  // 原先在这里 push 到 warnings，导致每张卡片都重复一遍同样的长句；改由发布隧道页顶部提示一次。
  return { https, warnings };
}

/** 这台服务器的 nginx 是否不支持 bcrypt（只认 apr1 兼容格式）——页面级提示用 */
export function nginxApr1Only(tunnel: TunnelView | undefined | null): boolean {
  const extra = tunnel?.protectionCheck?.extra as Record<string, unknown> | null | undefined;
  const env = extra?.env as Record<string, unknown> | null | undefined;
  return Boolean(env && typeof env === "object" && env.bcrypt === false);
}

export function httpsLight(
  t: TunnelView,
  https: ExtraHttps | null,
): { level: "red" | "yellow"; text: string; hint?: string } | null {
  if (!https) return null;
  const { password, ip } = accessFlags(t.access);
  const urlHttps = (t.url ?? "").startsWith("https://");
  const plainOpen = https.enabled === true && https.redirect80 === false;
  if (urlHttps && https.enabled === false) {
    return {
      level: "red",
      text: "网址是 https，但服务器上没有 443 站点",
      hint: "外部（访客）无法访问；请先到面板启用证书和 https",
    };
  }
  // 只在证书真的过期后提示；还剩几天（含不到一天 → certDays=0）都不提，避免长期黄条。
  const certExpired =
    https.certExpired === true ||
    (typeof https.certDays === "number" && https.certDays < 0);
  if (certExpired) {
    return {
      level: "red",
      text: "证书已过期",
      hint: "浏览器会提示警告；请到面板点击「续签证书」",
    };
  }
  if (password && plainOpen) {
    return {
      level: "red",
      text: "密码可通过 http:// 明文提交",
      hint: "等同明文传输密码；请到面板启用「强制 HTTPS」（80 跳转 443）",
    };
  }
  if (ip && plainOpen) {
    return {
      level: "yellow",
      text: "http:// 打开时内容不加密",
      hint: "虽然仅白名单 IP 可访问，仍建议在面板启用「强制 HTTPS」",
    };
  }
  if (!password && !ip && plainOpen) {
    return {
      level: "yellow",
      text: "http:// 和 https:// 均可访问",
      hint: "建议在面板启用「强制 HTTPS」，将 http:// 自动跳转到 https://",
    };
  }
  return null;
}

// ---------- 漂移字段 → 人话 ----------

const DRIFT_TEXT: Record<string, string> = {
  conf: "云端未找到这条隧道的站点配置",
  password: "密码开关不一致",
  ip: "IP 白名单开关不一致",
  allowIps: "白名单中的 IP 不一致",
  htpasswd: "服务器上还没有密码文件",
};

function driftText(fields: string[]): string {
  const list = fields.map((f) => DRIFT_TEXT[f] ?? f).join("、");
  return list || "云端与设置不一致";
}

function timeText(at: number): string {
  return new Date(at).toLocaleString("zh-CN", {
    month: "numeric",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  });
}

// ---------- 一份状态，两处渲染（网址节点的门锁 + 卡片底部的问题条） ----------

export interface ProtectionStatusView {
  run(): void;
  checking: boolean;
  lock: { tone: "ok" | "warn" | "danger"; title: string };
  /** 需要在门锁后面补一个「核对」入口 */
  needsCheck: boolean;
  /** 云端对不上 / 核对失败 / https 灯：都是要说一句的状态 */
  issues: ReactNode;
}

/**
 * 访问保护的共享状态。卡片把门锁放进网址节点，把 issues 放在卡片底部；
 * 两处共用同一份检查结果，不会各查一次。
 */
export function useProtectionStatus(
  tunnel: TunnelView,
  onOpenNginx?: (tunnel: TunnelView) => void,
): ProtectionStatusView {
  const [state, setState] = useState<CheckState | null>(null);
  const [driftHidden, setDriftHidden] = useState(false);
  const { password, ip } = accessFlags(tunnel.access);
  const check = tunnel.protectionCheck;
  const now = Date.now();
  const summary = protectionSummary(tunnel);
  const lock = lockLabel(tunnel);

  // 把设置拼成一个字符串：快照每 800ms 刷新一次，内容没变时不要清掉检查结果。
  const settingKey = `${tunnel.id}|${password ? "p" : ""}${ip ? "i" : ""}|${
    tunnel.hasPassword ? 1 : 0
  }|${tunnel.accessDetail ?? ""}|${tunnel.url ?? ""}|${tunnel.accessUser ?? ""}`;

  useEffect(() => {
    setState(null);
  }, [settingKey]);

  const run = () => {
    setState({ phase: "loading" });
    void (async () => {
      try {
        const cloud = await checkTunnelCloud(tunnel.id, "full");
        const actual =
          cloud.actual ??
          cloud.check.cloud ?? {
            confFound: false,
            passwordOn: false,
            ipOn: false,
            allowIps: [],
            htpasswdExists: false,
          };
        setState({ phase: "done", actual, cloud, at: Date.now() });
      } catch {
        // 新命令没上线 / 浏览器预览：退回旧的 check_tunnel_access
        try {
          const actual = await checkTunnelAccess(tunnel.id);
          setState({ phase: "done", actual, cloud: null, at: Date.now() });
        } catch (e) {
          setState({ phase: "error", message: errorText(e) });
        }
      }
    })();
  };

  const freshCheck = state?.phase === "done" && state.cloud ? state.cloud.check : null;
  const { https, warnings } = readExtra(freshCheck ?? check);
  const light = httpsLight(tunnel, https);
  const httpsDismissKey = `https:${tunnel.id}`;
  const [httpsDismissed, setHttpsDismissed] = useState(() =>
    isDismissed(httpsDismissKey, HTTPS_DISMISS_MS),
  );

  const checkStatus = check?.status ?? "unknown";
  const checkTs = check?.ts ?? null;
  const stale = checkTs === null || now - checkTs > FRESH_MS;
  const result = state?.phase === "done" ? cloudCheck(tunnel, state.actual) : null;
  const showDrift = checkStatus === "drift" && !driftHidden;

  const checkTitle = !password && !ip ? "这条隧道当前没有访问保护" : checkTs === null
    ? "还没核对过云端"
    : `上次核对：${timeText(checkTs)}`;

  const needsCheck =
    Boolean(password || ip) &&
    (checkStatus === "unknown" ||
      checkStatus === "error" ||
      checkStatus === "drift" ||
      (checkStatus === "ok" && stale));

  const issues = (
    <>
      {showDrift && (
        <div className="drift-bar">
          <span title={`${driftText(check?.driftFields ?? [])}；重新粘贴一次云端配置即可修复`}>
            云端与设置不一致
          </span>
          {onOpenNginx ? (
            <button className="link-btn" onClick={() => onOpenNginx(tunnel)}>
              打开云端配置
            </button>
          ) : null}
          <button className="link-btn" onClick={run}>
            重新核对
          </button>
          <button className="link-btn" onClick={() => setDriftHidden(true)}>
            先不管
          </button>
        </div>
      )}

      {checkStatus === "error" && (
        <div className="drift-bar error">
          <span title={check?.error ?? "原因未知"}>云端核对失败</span>
          <button className="link-btn" onClick={run}>
            再检查一次
          </button>
        </div>
      )}

      {result && result.tone === "warn" && (
        <div className="warn-line" title={result.hint}>
          {result.text}
        </div>
      )}
      {result && result.tone === "ok" && (
        <div className="reason-line ok">
          <span className="text">{result.text}</span>
        </div>
      )}
      {result?.htpasswdMissing && (
        <div className="warn-line" title="密码可能无法使用，请在云端配置中重新生成">
          服务器上还没有密码文件
        </div>
      )}
      {state?.phase === "error" && (
        <div className="warn-line">检查失败：{state.message}</div>
      )}

      {light && !httpsDismissed && (
        <div
          className={light.level === "red" ? "error-line" : "warn-line"}
          title={light.hint}
        >
          {light.text}
          {onOpenNginx ? (
            <button className="link-btn" onClick={() => onOpenNginx(tunnel)}>
              怎么改
            </button>
          ) : null}
          {light.level === "red" && (
            <button
              className="link-btn"
              onClick={() => {
                dismiss(httpsDismissKey);
                setHttpsDismissed(true);
              }}
            >
              暂不处理
            </button>
          )}
        </div>
      )}

      {warnings.map((text, index) => (
        <div className="warn-line" key={index}>
          {text}
        </div>
      ))}
    </>
  );

  return {
    run,
    checking: state?.phase === "loading",
    lock: { tone: lock.tone, title: summary.label ? `${summary.label}；${checkTitle}` : checkTitle },
    needsCheck,
    issues,
  };
}

function LockGlyph({ open }: { open: boolean }) {
  return (
    <svg viewBox="0 0 12 14" aria-hidden="true">
      <rect x="1.2" y="6" width="9.6" height="7" rx="1.6" />
      {open ? (
        <path d="M3.6 6V4.2a2.6 2.6 0 0 1 5.2 0v.9" />
      ) : (
        <path d="M3.6 6V4.2a2.4 2.4 0 0 1 4.8 0V6" />
      )}
    </svg>
  );
}

/** 网址节点里的门锁：点它去改密码 / 白名单 */
export function ProtectionLock({
  tunnel,
  prot,
  onEdit,
}: {
  tunnel: TunnelView;
  prot: ProtectionStatusView;
  onEdit?: (tunnel: TunnelView) => void;
}) {
  const label = lockLabel(tunnel);
  const className = `route-lock ${label.tone}`;
  return (
    <div className="route-lock-row">
      {onEdit ? (
        <button
          type="button"
          className={className}
          title={prot.lock.title}
          onClick={() => onEdit(tunnel)}
        >
          <LockGlyph open={label.tone !== "ok"} />
          <span>{label.label}</span>
        </button>
      ) : (
        <span className={className} title={prot.lock.title}>
          <LockGlyph open={label.tone !== "ok"} />
          <span>{label.label}</span>
        </span>
      )}
      {prot.needsCheck ? (
        <button
          type="button"
          className="route-check"
          disabled={prot.checking}
          title="核对云端实际生效的保护"
          onClick={prot.run}
        >
          {prot.checking ? "核对中" : "核对"}
        </button>
      ) : null}
    </div>
  );
}

/** 卡片底部的问题条：漂移、核对失败、HTTPS 灯、云端警告 */
export function ProtectionIssues({ prot }: { prot: ProtectionStatusView }) {
  return <>{prot.issues}</>;
}
