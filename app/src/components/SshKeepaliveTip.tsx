// 服务器 SSH 保活引导：服务器列表页顶部的折叠提示卡。
// 客户端断电/断网时来不及发 FIN，服务器会以为旧连接还活着，旧会话一直占着云端端口，
// 新隧道发布失败（实测能挂两天半）；非 root 用户在服务器上清不掉这种残留。
// 开启保活后，死会话 90 秒内被回收。面板法、改配置文件法、确认生效法都在这张卡里。

import { useState } from "react";

import { copyWithToast } from "../copy/clipboard";
// 卡片复用弹层里的「可选块」样式（optional-block / optional-head），单独引入保证样式加载
import "../styles/modals.css";

/** 要加进 sshd_config 的两行 */
const SSHD_LINES = "ClientAliveInterval 30\nClientAliveCountMax 3";

/** 改完配置后的校验 + 重载命令（服务名：Debian/Ubuntu 是 ssh，CentOS/RHEL 是 sshd） */
const RELOAD_CMDS = [
  "# 先校验语法，没报错再重载（reload 不会断开现有连接）",
  "sshd -t",
  "systemctl reload ssh   # Debian/Ubuntu；CentOS/RHEL 把这行改成 systemctl reload sshd",
].join("\n");

/** 怎么确认生效 */
const CHECK_CMDS = [
  "grep ClientAlive /etc/ssh/sshd_config",
  "sshd -T | grep -i clientalive   # 有 root 权限时看实际生效值",
].join("\n");

export function SshKeepaliveTip() {
  const [open, setOpen] = useState(false);

  return (
    <>
      <section className="keepalive-line">
      <span className="title">SSH 保活</span>
      <span className="tag">建议开启</span>
      <span className="actions">
        <button
          className="link-btn"
          aria-expanded={open}
          aria-controls="ssh-keepalive-tip-body"
          onClick={() => setOpen((v) => !v)}
        >
          {open ? "收起" : "怎么设"}
        </button>
      </span>
    </section>
    {open && (
      <div className="keepalive-body">
        <div id="ssh-keepalive-tip-body">
          <p className="hint">
            不设置也能用；但电脑断电、断网时来不及跟服务器说「再见」，服务器会把旧连接当成还活着，一直占着云端端口，新隧道要等它自己超时才能发布成功。开启后，这种死会话 90 秒内就会被回收。
          </p>
          <p className="hint">
            <strong>为什么要开：</strong>
            隧道靠服务器上的 sshd 守着云端端口。你电脑突然断电、断网时，旧连接没人去断，服务器就一直以为它还活着；普通账号在服务器上清不掉这种残留（清理它的进程要 root 权限），端口只能干等——实测最长能挂两天半。
          </p>

          <p className="hint">
            <strong>做法一：在服务器面板里改（宝塔、小皮面板等）：</strong>
          </p>
          <ol className="steps-list">
            <li>
              登录服务器面板，找到 SSH 设置（宝塔：安全 → SSH 管理；小皮：系统设置 → SSH）。
            </li>
            <li>
              把「超时时间 / 保活间隔」设为 30 秒，把「保活次数」设为 3。
            </li>
            <li>保存；面板如果问要不要重载 SSH，选「是」。</li>
          </ol>

          <div className="optional-head">
            <span className="field-label">
              做法二：直接改配置文件（能 SSH 登录服务器就用这个）
            </span>
            <button
              className="link-btn"
              onClick={() =>
                void copyWithToast(
                  SSHD_LINES,
                  "已复制两行配置，贴到 /etc/ssh/sshd_config 末尾",
                )
              }
            >
              复制两行
            </button>
          </div>
          <pre className="log-view">{SSHD_LINES}</pre>
          <p className="hint">
            把这两行加到 <span className="mono">/etc/ssh/sshd_config</span> 末尾（文件里已有
            ClientAlive 开头的行，就把值改成一样），然后校验语法并重载：
          </p>

          <div className="optional-head">
            <span className="field-label">校验并重载 SSH</span>
            <button
              className="link-btn"
              onClick={() =>
                void copyWithToast(RELOAD_CMDS, "已复制命令，在服务器上执行")
              }
            >
              复制命令
            </button>
          </div>
          <pre className="log-view">{RELOAD_CMDS}</pre>
          <p className="hint">
            Debian/Ubuntu 的 SSH 服务名是 <span className="mono">ssh</span>，
            CentOS/RHEL 是 <span className="mono">sshd</span>；reload 不会踢掉正在跑的隧道。
          </p>

          <div className="optional-head">
            <span className="field-label">怎么确认生效</span>
            <button
              className="link-btn"
              onClick={() =>
                void copyWithToast(CHECK_CMDS, "已复制检查命令")
              }
            >
              复制命令
            </button>
          </div>
          <pre className="log-view">{CHECK_CMDS}</pre>
          <p className="hint">
            能查出 <span className="mono">ClientAliveInterval 30</span> 和{" "}
            <span className="mono">ClientAliveCountMax 3</span> 就是生效了。
            副作用只用知道一条：最坏情况也就是断电、强制关机后，服务器 90 秒回收旧会话；这期间隧道会自动重试（应用已经改成端口被占不再停手）。
          </p>
        </div>
      </div>
    )}
    </>
  );
}
