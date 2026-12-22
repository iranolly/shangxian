// 一条隧道的路径图：本机端口 → 云端服务器 → 网址。
// 设计意图（2026-11 界面重排）：路径、方向和「断在哪一段」由布局说明，
// 正常状态不写解释句；出问题时由卡片底部的原因条给动作。

import type { ReactNode } from "react";

import type { TunnelView } from "../../api";

type LinkState = "ok" | "busy" | "down" | "error" | "idle" | "unlinked";

interface Props {
  tunnel: TunnelView;
  /** 云端服务器名字；服务器被删时传「服务器已删除」这类说法 */
  serverName: string;
  /** 网址节点里的门锁徽标（访问保护） */
  lock?: ReactNode;
  /** 网址没有配置时显示的说法 */
  noUrlText?: string;
}

/** 失败原因落在哪一段：本机、连不上云端、还是云端端口被占 */
type FailAt = "local" | "link" | "cloud" | null;

/** 机器码 → 断在哪一段。机器码比 status 准：重试中的隧道也可能已经有明确原因。 */
function failAt(tunnel: TunnelView): FailAt {
  switch (tunnel.reasonCode) {
    case "remotePortBusy":
      return "cloud";
    case "serverMissing":
      return "cloud";
    case "serviceMissing":
    case "serviceDown":
      return "local";
    case "sshMissing":
    case "authDenied":
    case "hostKeyChanged":
    case "keyUnusable":
    case "dnsFail":
    case "connRefused":
    case "netTimeout":
    case "connReset":
    case "spawnFail":
      return "link";
    default:
      break;
  }
  // 没有机器码（旧后端 / 演示数据）：只能看「那次失败时本机服务在不在」
  if (tunnel.status === "error" && !tunnel.serviceOk) return "local";
  return null;
}

interface RouteStates {
  link1: LinkState;
  link2: LinkState;
  localBad: boolean;
  cloudBad: boolean;
  /** 断口画在哪一段（只在 error 状态画：重试中的隧道只是「这一端有问题」） */
  cutAt: 1 | 2 | null;
}

/** 状态 → 连线外观。形状和颜色同时变，不只靠颜色区分。 */
export function routeStates(tunnel: TunnelView): RouteStates {
  const state: RouteStates = {
    link1: "ok",
    link2: "ok",
    localBad: false,
    cloudBad: false,
    cutAt: null,
  };

  if (tunnel.status === "paused" || !tunnel.enabled) {
    return { ...state, link1: "idle", link2: "idle" };
  }

  const fail = failAt(tunnel);
  // 本机服务没起来：不管隧道在不在重试，本机这一端就是坏的
  if (fail === "local" || (tunnel.status !== "error" && !tunnel.serviceOk)) {
    state.localBad = true;
    state.link1 = tunnel.status === "connecting" ? "busy" : "error";
  }
  if (fail === "cloud") {
    state.cloudBad = true;
  }

  if (tunnel.status === "connecting") {
    // 连接中：第一段在流动；网址那一段还没通，用「未接通」的浅线，不是暂停的意思
    return {
      ...state,
      link1: state.localBad ? "down" : "busy",
      link2: "unlinked",
      cutAt: null,
    };
  }

  if (tunnel.status === "disconnected") {
    return {
      ...state,
      link1: "down",
      link2: "unlinked",
      cutAt: null,
    };
  }

  if (tunnel.status === "error") {
    if (fail === "cloud") {
      return {
        ...state,
        cloudBad: true,
        link1: state.localBad ? "error" : "ok",
        link2: "error",
        cutAt: 2,
      };
    }
    if (fail === "local") {
      return { ...state, localBad: true, link1: "error", link2: "unlinked", cutAt: 1 };
    }
    // 连不上云端 / 没有机器码的失败：断在第一段
    return { ...state, link1: "error", link2: "unlinked", cutAt: 1 };
  }

  // 正在发布：SSH 是通的，只是本机服务没应答 —— 标红本机这一端，别把线画断
  return state;
}

function Link({ state, cut }: { state: LinkState; cut?: "x" | null }) {
  return (
    <div className="route-link" data-state={state} aria-hidden="true">
      <div className="bar" />
      {cut === "x" ? <span className="cut">✕</span> : null}
    </div>
  );
}

export function Route({ tunnel, serverName, lock, noUrlText = "还没配网址" }: Props) {
  const s = routeStates(tunnel);
  const url = tunnel.url?.trim() || "";
  const urlText = url || noUrlText;
  const noPort = tunnel.localPort <= 0;
  const label = [
    noPort ? "本机无端口" : `本机 ${tunnel.localPort}`,
    `云端 ${serverName} ${tunnel.remotePort}`,
    url ? `网址 ${url}` : "还没配网址",
  ].join("，");

  return (
    <div className="route" role="group" aria-label={label}>
      <div className={`route-node local${s.localBad ? " bad" : ""}`}>
        <div className="role">本机</div>
        <div className="value">{noPort ? "无端口" : tunnel.localPort}</div>
        <div className="sub" title={tunnel.serviceName}>
          {tunnel.serviceName}
        </div>
      </div>

      <Link state={s.link1} cut={s.cutAt === 1 ? "x" : null} />

      <div className={`route-node cloud${s.cloudBad ? " bad" : ""}`}>
        <div className="role">云端</div>
        <div className="sub" title={`${serverName} ${tunnel.remotePort}`}>
          {serverName}
          <span> · </span>
          <span className="mono">{tunnel.remotePort}</span>
        </div>
      </div>

      <Link state={s.link2} cut={s.cutAt === 2 ? "x" : null} />

      <div className="route-node url">
        <div className="role">网址</div>
        <div className="value" title={url || undefined}>
          {urlText}
        </div>
        {lock}
      </div>
    </div>
  );
}
