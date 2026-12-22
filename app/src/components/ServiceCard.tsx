// 一张本机服务卡片（2026-11 重排）：端口是主角，程序名贴在旁边，
// 看护 / 开机自启是两个真开关（滑块），发布到几条隧道用「N 条隧道 →」表示。
// 卡片只收稳定 props，实体字段自己从 store 订阅。

import { memo } from "react";

import type { ServiceView } from "../api";
import { serviceStatusMeta } from "../copy/status";
import { actions } from "../store/actions";
import { usePending } from "../store/pendingStore";
import { useService } from "../store/useStore";
import "../styles/route.css";
import { FixRibbon } from "./card/FixRibbon";
import { MenuButton } from "./card/Menu";
import { toggleSelect, useIsSelected } from "./list/listPrefs";

interface Props {
  serviceId: string;
  selectable: boolean;
  onStop(id: string): void;
  onEdit(id: string): void;
  onLogs(id: string): void;
  onRemove(id: string): void;
  /** 点「N 条隧道 →」：跳到发布隧道页 */
  onOpenTunnels?: () => void;
}

/** 从完整路径里取程序名，卡片上只显示名字就够了 */
function baseName(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}

/** 端口方块的语气：坏状态自己变色，形状（等宽大号数字）不变 */
function portTone(service: ServiceView): "bad" | "warn" | "idle" | undefined {
  if (service.processOnly) return undefined;
  if (service.status === "failed" || service.status === "not_listening") return "bad";
  if (service.status === "running" && service.health === "down") return "warn";
  if (service.status === "stopped" || service.status === "starting") return "idle";
  return undefined;
}

function ServiceCardInner(props: Props) {
  const service = useService(props.serviceId);
  if (!service) return null;
  return <ServiceBody service={service} {...props} />;
}

function ServiceBody({ service, ...props }: Props & { service: ServiceView }) {
  const { serviceId, selectable, onStop, onEdit, onLogs, onRemove, onOpenTunnels } = props;
  const pending = usePending(`service:${serviceId}`);
  const selected = useIsSelected("services", serviceId);
  const processOnly = service.processOnly === true;
  const meta = serviceStatusMeta(service.status, processOnly);
  // 没填启动程序 = 只监控：看护 / 开机自启都用不上
  const noLaunch = !service.launchExe;
  const isUp =
    service.status === "starting" ||
    service.status === "running" ||
    service.status === "not_listening";
  /** 没在跑，但端口上已经有别的程序在听（无端口模式不适用） */
  const occupied = !processOnly && !isUp && service.health === "up";

  return (
    <article className="card" data-pending={pending ? "true" : undefined}>
      <div className="card-head">
        {selectable ? (
          <label className="select-box">
            <input
              type="checkbox"
              checked={selected}
              aria-label={`选择「${service.name}」`}
              onChange={(e) => toggleSelect("services", serviceId, e.target.checked)}
            />
          </label>
        ) : null}
        <span className={`dot ${service.status}`} aria-hidden="true" />
        <span className={`status-word ${service.status}`}>{meta.word}</span>
        <span className="name" title={service.note ? `${service.name} · ${service.note}` : service.name}>
          {service.name}
        </span>
        <span className="head-right">
          {noLaunch ? null : isUp ? (
            <button
              className="btn btn-ghost btn-sm"
              disabled={pending}
              aria-busy={pending}
              onClick={() => onStop(serviceId)}
            >
              {pending ? "停止中…" : "停止"}
            </button>
          ) : (
            <button
              className="btn btn-primary btn-sm"
              disabled={pending}
              aria-busy={pending}
              title={occupied ? "端口上已有别的程序在监听，启动可能失败" : undefined}
              onClick={() => actions.serviceStart(serviceId)}
            >
              {pending ? "启动中…" : "启动"}
            </button>
          )}
          <MenuButton
            disabled={false}
            items={[
              { label: "编辑本机服务", run: () => onEdit(serviceId) },
              { label: "查看程序日志", run: () => onLogs(serviceId) },
              {
                label: "删除本机服务",
                run: () => onRemove(serviceId),
                danger: true,
                dividerBefore: true,
                disabled: pending,
              },
            ]}
          />
        </span>
      </div>

      <div className="svc-body">
        {processOnly ? (
          <span
            className="port-chip is-mode"
            title="无端口：只看程序是否存活"
          >
            <span className="label">无端口</span>
            常驻进程
          </span>
        ) : (
          <span
            className="port-chip"
            data-tone={portTone(service)}
            title={
              service.status === "running" && service.health === "up"
                ? "这个端口能连上"
                : service.status === "running" && service.health === "down"
                  ? "程序在跑，但端口连不上"
                  : undefined
            }
          >
            <span className="label">端口</span>
            {service.localPort}
          </span>
        )}

        <span className="svc-prog">
          <span className="v" title={service.launchExe ?? undefined}>
            {noLaunch ? "只看状态，不启动" : baseName(service.launchExe ?? "")}
          </span>
        </span>

        {occupied ? <span className="tag">端口被占用</span> : null}
        {service.logOverflowed ? <span className="tag">日志已分段</span> : null}

        <div className="svc-right">
          <label
            className="sw-toggle"
            title={noLaunch ? "未填写启动程序，无法使用" : "发现掉线时自动重启"}
          >
            <input
              type="checkbox"
              checked={service.watch}
              disabled={noLaunch || pending}
              onChange={(e) => actions.serviceToggleWatch(serviceId, e.target.checked)}
            />
            <span className="sw-track" />
            <span>看护</span>
          </label>
          <label
            className="sw-toggle"
            title={noLaunch ? "未填写启动程序，无法使用" : "开机时一并启动这个程序"}
          >
            <input
              type="checkbox"
              checked={service.autostart}
              disabled={noLaunch || pending}
              onChange={(e) => actions.serviceToggleAutostart(serviceId, e.target.checked)}
            />
            <span className="sw-track" />
            <span>开机自启</span>
          </label>

          {processOnly ? null : service.tunnelCount > 0 ? (
            <button
              className="link-btn tunnel-count"
              title={service.tunnelNames.join("、")}
              onClick={onOpenTunnels}
            >
              {service.tunnelCount} 条隧道 →
            </button>
          ) : (
            <span className="tag">未发布</span>
          )}
        </div>
      </div>

      <FixRibbon serviceId={serviceId} onLogs={onLogs} onEditPort={onEdit} />
    </article>
  );
}

export const ServiceCard = memo(ServiceCardInner);
