// 重试倒计时 / 掉线提示（D4 §3.3 RetryLine）。
// 倒计时以「收到快照的本地时刻」为基准：每个轮询周期后端会重给 retryInSecs，误差 ≤1 个周期。

import { useEffect, useState } from "react";

import { useTunnel } from "../../store/useStore";
import { formatRetryIn } from "./time";

interface Props {
  tunnelId: string;
}

export function RetryLine({ tunnelId }: Props) {
  const tunnel = useTunnel(tunnelId);
  const retryInSecs = tunnel?.retryInSecs ?? null;
  const [baseline, setBaseline] = useState<{ secs: number; at: number } | null>(null);
  const [, setTick] = useState(0);

  // 快照给了新的倒计时：重新记基准时刻
  useEffect(() => {
    if (retryInSecs == null) {
      setBaseline(null);
      return;
    }
    setBaseline({ secs: retryInSecs, at: Date.now() });
  }, [retryInSecs]);

  useEffect(() => {
    if (!baseline) return;
    const timer = window.setInterval(() => setTick((n) => n + 1), 1000);
    return () => window.clearInterval(timer);
  }, [baseline]);

  if (!tunnel) return null;
  // 正在发布 / 已暂停 / 出错：都不显示倒计时（出错由修复带负责）
  if (tunnel.status === "running" || tunnel.status === "paused" || tunnel.status === "error") {
    return null;
  }

  const retryState = tunnel.retryState ?? (tunnel.enabled ? "active" : "stopped");
  if (retryState === "active" && baseline) {
    const elapsed = Math.floor((Date.now() - baseline.at) / 1000);
    const remaining = Math.max(0, baseline.secs - elapsed);
    return (
      <span className="retry-line">
        {remaining > 0
          ? `第 ${(tunnel.attempt ?? 0) + 1} 次重试，${formatRetryIn(remaining)}`
          : "重试中…"}
      </span>
    );
  }

  if (tunnel.status === "disconnected") {
    return retryState === "stopped" ? (
      <span
        className="retry-line"
        title="自动重试已停；先点「暂停」，再点「开始发布」就会重新尝试"
      >
        重试已停
      </span>
    ) : (
      <span className="retry-line">自动重试中</span>
    );
  }

  return null;
}
