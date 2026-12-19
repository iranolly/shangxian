// 一张发布隧道卡片（2026-11 重排）：
// 卡头 = 名字 + 动作；路径图的两条绿箭头自己表达「在发布」；
// 状态词只在非「发布中」时出现（发布中只留给读屏）；脚注只放重试进度；出问题才多一行原因。
// 纪律：卡片只收稳定 props（id / 回调），实体字段自己从 store 订阅（React.memo 才有效）。

import { memo } from "react";

import type { TunnelView } from "../api";
import { TUNNEL_STATUS_META } from "../copy/status";
import { actions } from "../store/actions";
import { usePending } from "../store/pendingStore";
import { useServer, useTunnel } from "../store/useStore";
import "../styles/route.css";
import { CardMenu } from "./card/CardMenu";
import { FixRibbon } from "./card/FixRibbon";
import { RetryLine } from "./card/RetryLine";
import { Route } from "./card/Route";
import { toggleSelect, useIsSelected } from "./list/listPrefs";
import {
  ProtectionIssues,
  ProtectionLock,
  useProtectionStatus,
} from "./ProtectionStatus";

interface Props {
  tunnelId: string;
  /** 批量模式：显示勾选框 */
  selectable: boolean;
  onEdit(id: string): void;
  onLogs(id: string): void;
  onNginx(id: string): void;
  onClone(id: string): void;
  onRemove(id: string): void;
  onOpenProtection?(id: string): void;
  onAudit?(id: string): void;
  onGoToServices?(): void;
}

/** 先拿到实体再渲染：路径图只在隧道存在时才画，hooks 不会越界 */
function TunnelCardInner(props: Props) {
  const tunnel = useTunnel(props.tunnelId);
  if (!tunnel) return null;
  return <TunnelBody tunnel={tunnel} {...props} />;
}

function TunnelBody({ tunnel, ...props }: Props & { tunnel: TunnelView }) {
  const { tunnelId, selectable, onEdit, onLogs, onNginx, onClone, onRemove } = props;
  const { onOpenProtection, onAudit, onGoToServices } = props;
  const server = useServer(tunnel.serverId);
  const pending = usePending(`tunnel:${tunnelId}`);
  const selected = useIsSelected("tunnels", tunnelId);
  // 访问保护的状态只有一份：门锁进网址节点，问题条留在卡片底部
  const prot = useProtectionStatus(tunnel, (t) => onNginx(t.id));
  const meta = TUNNEL_STATUS_META[tunnel.status];
  const serverName = server?.name ?? "服务器已删除";
  const showFoot =
    tunnel.status === "running" ||
    tunnel.status === "disconnected" ||
    tunnel.status === "connecting";

  return (
    <article className="card" data-pending={pending ? "true" : undefined}>
      <div className="card-head">
        {selectable ? (
          <label className="select-box">
            <input
              type="checkbox"
              checked={selected}
              aria-label={`选择「${tunnel.name}」`}
              onChange={(e) => toggleSelect("tunnels", tunnelId, e.target.checked)}
            />
          </label>
        ) : null}
        {tunnel.status !== "running" ? (
          <span className={`dot ${tunnel.status}`} aria-hidden="true" />
        ) : null}
        <span
          className={`status-word ${tunnel.status}${
            tunnel.status === "running" ? " sr-only" : ""
          }`}
        >
          {meta.word}
        </span>
        <span className="name" title={tunnel.name}>
          {tunnel.name}
        </span>
        <span className="head-right">
          {tunnel.enabled ? (
            <button
              className="btn btn-ghost btn-sm"
              disabled={pending}
              aria-busy={pending}
              onClick={() => actions.tunnelPause(tunnelId)}
            >
              {pending ? "暂停中…" : "暂停"}
            </button>
          ) : (
            <button
              className="btn btn-primary btn-sm"
              disabled={pending}
              aria-busy={pending}
              onClick={() => actions.tunnelStart(tunnelId)}
            >
              {pending ? "处理中…" : "开始发布"}
            </button>
          )}
          <CardMenu
            tunnel={tunnel}
            pending={pending}
            onEdit={onEdit}
            onNginx={onNginx}
            onLogs={onLogs}
            onClone={onClone}
            onOpenProtection={onOpenProtection ?? (() => undefined)}
            onAudit={onAudit ?? (() => undefined)}
            onRemove={onRemove}
          />
        </span>
      </div>

      <Route
        tunnel={tunnel}
        serverName={serverName}
        lock={
          <ProtectionLock
            tunnel={tunnel}
            prot={prot}
            onEdit={onOpenProtection ? (t) => onOpenProtection(t.id) : undefined}
          />
        }
      />

      {showFoot ? (
        <div className="card-foot">
          <RetryLine tunnelId={tunnelId} />
        </div>
      ) : null}

      {/* 本机服务没在跑：只在隧道本身没别的问题时补一句，不跟修复带叠两层字 */}
      {!tunnel.serviceOk && tunnel.status === "running" ? (
        <div className="reason-line warn">
          <span className="text">本机服务没在跑，别人打不开</span>
          <span className="actions">
            {onGoToServices ? (
              <button className="link-btn" onClick={onGoToServices}>
                去启动
              </button>
            ) : null}
          </span>
        </div>
      ) : null}

      <FixRibbon tunnelId={tunnelId} onLogs={onLogs} onEditPort={onEdit} />

      <ProtectionIssues prot={prot} />
    </article>
  );
}

export const TunnelCard = memo(TunnelCardInner);
