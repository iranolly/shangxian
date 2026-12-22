// 卡片底部的修复带（D4 §3.3 FixRibbon）：
// 命令失败（noticeStore 就地错误）优先，其次是坏状态原因；最多两个动作，第一个必须是动词。

import { serviceStatusMeta, TUNNEL_STATUS_META } from "../../copy/status";
import { actions } from "../../store/actions";
import { clearNotice, useNotice } from "../../store/noticeStore";
import { usePending } from "../../store/pendingStore";
import { useService, useTunnel } from "../../store/useStore";
import { formatDay } from "./time";

/** 修复带只说两个字以内的结论；原话（含上次失败时间）放鼠标提示里 */
const TUNNEL_SHORT: Record<string, string> = {
  remotePortBusy: "云端端口被占",
  serverMissing: "服务器已删除",
  serviceMissing: "本机服务没在跑",
  serviceDown: "本机服务没在跑",
  authDenied: "登录被拒",
  hostKeyChanged: "服务器指纹变了",
  dnsFail: "域名解析失败",
  connRefused: "云端拒绝连接",
  netTimeout: "连不上云端",
  connReset: "连接被断开",
  sshMissing: "没找到 ssh",
  keyUnusable: "密钥不能用",
  retryStopped: "重试已停",
};

const SERVICE_SHORT: Record<string, string> = {
  not_listening: "端口连不上",
  failed: "启动失败",
  starting: "正在启动",
};

interface Props {
  tunnelId?: string;
  serviceId?: string;
  onLogs?(id: string): void;
  onEditPort?(id: string): void;
}

export function FixRibbon({ tunnelId, serviceId, onLogs, onEditPort }: Props) {
  const key = tunnelId ? `tunnel:${tunnelId}` : serviceId ? `service:${serviceId}` : "";
  const notice = useNotice(key);
  const pending = usePending(key);
  const tunnel = useTunnel(tunnelId ?? "");
  const service = useService(serviceId ?? "");

  if (notice) {
    return (
      <div className="fix-ribbon error" role="status">
        <span className="fix-text">⚠ {notice}</span>
        <span className="fix-actions">
          <button className="link-btn" onClick={() => clearNotice(key)}>
            知道了
          </button>
        </span>
      </div>
    );
  }

  if (tunnelId && tunnel) {
    const tunnelBad =
      tunnel.status === "error" ||
      tunnel.status === "disconnected" ||
      (tunnel.status === "connecting" && Boolean(tunnel.reason || tunnel.lastFailure));
    if (!tunnelBad) return null;
    const meta = TUNNEL_STATUS_META[tunnel.status];
    const reason = tunnel.reason || tunnel.lastFailure?.reason || meta.sentence;
    const portBusy = tunnel.reasonCode === "remotePortBusy";
    const short =
      TUNNEL_SHORT[tunnel.reasonCode ?? ""] ??
      (tunnel.status === "error" ? "发布失败" : tunnel.status === "disconnected" ? "连不上云端" : "正在连接");
    return (
      <div className={`fix-ribbon ${tunnel.status}`} role="status">
        <span
          className="fix-text"
          title={tunnel.lastFailure ? `上次失败 ${formatDay(tunnel.lastFailure.ts)}：${reason}` : reason}
        >
          ⚠ {short}
        </span>
        <span className="fix-actions">
          {portBusy && onEditPort ? (
            <button className="btn btn-primary btn-sm" disabled={pending} onClick={() => onEditPort(tunnelId)}>
              修改云端端口
            </button>
          ) : null}
          {onLogs ? (
            <button className="link-btn" onClick={() => onLogs(tunnelId)}>
              查看日志
            </button>
          ) : null}
        </span>
      </div>
    );
  }

  if (serviceId && service) {
    const processOnly = service.processOnly === true;
    const serviceBad = service.status === "not_listening" || service.status === "failed";
    if (!serviceBad) return null;
    const meta = serviceStatusMeta(service.status, processOnly);
    const reason = service.reason || service.lastFailure?.reason || meta.sentence;
    const short =
      processOnly && service.status === "not_listening"
        ? "程序没在跑"
        : SERVICE_SHORT[service.status] ?? meta.word;
    return (
      <div className={`fix-ribbon ${service.status}`} role="status">
        <span
          className="fix-text"
          title={service.lastFailure ? `上次失败 ${formatDay(service.lastFailure.ts)}：${reason}` : reason}
        >
          ⚠ {short}
        </span>
        <span className="fix-actions">
          {(service.status === "failed" ||
            (processOnly && service.status === "not_listening")) &&
          service.launchExe ? (
            <button
              className="btn btn-primary btn-sm"
              disabled={pending}
              aria-busy={pending}
              onClick={() => actions.serviceStart(serviceId)}
            >
              再试一次
            </button>
          ) : null}
          {onLogs ? (
            <button className="link-btn" onClick={() => onLogs(serviceId)}>
              查看日志
            </button>
          ) : null}
          {service.status === "not_listening" && !processOnly && onEditPort ? (
            <button className="link-btn" onClick={() => onEditPort(serviceId)}>
              修改端口
            </button>
          ) : null}
        </span>
      </div>
    );
  }

  return null;
}
