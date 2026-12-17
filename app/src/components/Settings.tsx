// 文件：app/src/components/Settings.tsx
// 职责：设置抽屉，按标签页集中文件互传、AI 接入、文本输入、电源/BIOS、
// 远程操作、安全（TOTP）与审计日志的全部配置与操作入口。
// 说明：抽屉由 App 按需挂载，关闭即卸载，所有本地状态随之丢弃；
// 只有 settings.json 与凭据管理器里的内容会持久化。危险操作（向被控机
// 输入、运行命令、关机/重启）在执行前都用 window.confirm 二次确认。

import { useEffect, useState } from "react";
import {
  aiChat,
  type AuditEntry,
  aiConfigure,
  aiDescribeFrame,
  aiTask,
  auditRecent,
  launchRdp,
  probeTarget,
  pxeStart,
  pxeStop,
  shareWriteText,
  totpConfigure,
  type TargetProbe,
  winrmRun,
  aiModels,
  aiUsage,
  biosEntryPlan,
  ch9329Key,
  ch9329ReleaseAll,
  ch9329RunDialog,
  ch9329TypeText,
  fileServerStart,
  fileServerStop,
  secretStatus,
  settingsLoad,
  settingsSave,
  wakeOnLan,
  type ChatMessage,
} from "../lib/api";

/** 设置抽屉的属性。 */
interface Props {
  /** CH9329 是否已连接；未连接时禁用依赖键鼠的操作。 */
  inputConnected: boolean;
  /** 把提示或错误写到底部状态栏。 */
  onStatus: (message: string) => void;
  /** 关闭抽屉（父组件卸载它）。 */
  onClose: () => void;
}

/** 抽屉里的七个标签页。 */
type SettingsTab = "files" | "ai" | "input" | "power" | "remote" | "security" | "audit";

/** 等待指定毫秒，用于按键序列之间的节奏控制。 */
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * 设置抽屉组件。
 *
 * props 见 {@link Props}。首次挂载时读取已保存的设置与凭据状态；
 * 所有后端错误都通过 onStatus 交给父组件的状态栏显示。
 */
function Settings({ inputConnected, onStatus, onClose }: Props) {
  const [tab, setTab] = useState<SettingsTab>("ai");

  // 文件互传
  const [shareRoot, setShareRoot] = useState("D:\\KVM-Share");
  const [bind, setBind] = useState("127.0.0.1:8080");
  const [serverUrl, setServerUrl] = useState<string | null>(null);

  // AI
  const [baseUrl, setBaseUrl] = useState("https://opencode.ai/inference/go/v1");
  const [apiKey, setApiKey] = useState("");
  const [usageKey, setUsageKey] = useState("");
  const [model, setModel] = useState("");
  const [models, setModels] = useState<string[]>([]);
  const [usage, setUsage] = useState<string | null>(null);
  const [keySaved, setKeySaved] = useState(false);
  const [session] = useState("usb-kvm-" + Math.random().toString(36).slice(2, 10));
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [chatInput, setChatInput] = useState("");
  const [busy, setBusy] = useState(false);

  // 电源
  const [mac, setMac] = useState("");
  const [broadcast, setBroadcast] = useState("192.168.50.255");
  const [biosRunning, setBiosRunning] = useState(false);

  // 审计、文本输入、AI 看画面/闭环任务相关状态。
  const [auditEntries, setAuditEntries] = useState<AuditEntry[]>([]);
  const [typeText, setTypeText] = useState("");
  const [runCommand, setRunCommand] = useState("");
  const [visionPrompt, setVisionPrompt] = useState("描述这个画面里在做什么，有哪些窗口和文字。");
  const [visionAnswer, setVisionAnswer] = useState("");
  const [taskPrompt, setTaskPrompt] = useState("");
  const [taskAllow, setTaskAllow] = useState(false);
  const [taskAnswer, setTaskAnswer] = useState("");
  // 远程操作：目标主机、端口探测结果、WinRM 凭据与输出。
  const [targetHost, setTargetHost] = useState("192.168.50.2");
  const [probeResult, setProbeResult] = useState<TargetProbe | null>(null);
  const [winrmUser, setWinrmUser] = useState("");
  const [winrmPassword, setWinrmPassword] = useState("");
  const [winrmCommand, setWinrmCommand] = useState("whoami");
  const [winrmOutput, setWinrmOutput] = useState("");
  const [pxeRunning, setPxeRunning] = useState(false);
  // PXE 网络启动：地址池、引导文件与 TFTP 目录。
  const [poolStart, setPoolStart] = useState("192.168.50.100");
  const [poolEnd, setPoolEnd] = useState("192.168.50.200");
  const [bootFile, setBootFile] = useState("ipxe.efi");
  const [tftpRoot, setTftpRoot] = useState("D:\\KVM-Share");
  // 安全与凭据：USB 切换器状态、TOTP 输入及是否已保存。
  const [usbSwitch, setUsbSwitch] = useState(false);
  const [totpSecret, setTotpSecret] = useState("");
  const [totpSaved, setTotpSaved] = useState(false);

  // 首次挂载读取 settings.json 与凭据状态；失败只提示，不阻塞界面。
  useEffect(() => {
    settingsLoad()
      .then((saved) => {
        setBaseUrl(saved.ai_base_url);
        setModel(saved.ai_model);
        setShareRoot(saved.share_root);
        setBind(saved.file_server_bind);
        setMac(saved.peer_mac);
      })
      .catch((error) => onStatus(String(error)));
    Promise.all([secretStatus("ai-api-key"), secretStatus("ai-usage-key")])
      .then(([main, usage]) => setKeySaved(main || usage))
      .catch(() => undefined);
    secretStatus("totp-secret")
      .then(setTotpSaved)
      .catch(() => undefined);
  }, []);

  /** 把当前界面上的非敏感项整体写回 settings.json。 */
  const persistSettings = () =>
    settingsSave({
      ai_base_url: baseUrl,
      ai_model: model,
      ai_session: session,
      share_root: shareRoot,
      file_server_bind: bind,
      peer_mac: mac,
      direct_link_interface: "以太网",
    });

  /**
   * 统一执行异步操作：失败时把中文错误写进状态栏。
   * @param label 操作名
   * @param action 实际的后端调用
   */
  const run = async (label: string, action: () => Promise<unknown>) => {
    try {
      await action();
    } catch (error) {
      onStatus(label + "失败：" + String(error));
    }
  };

  /** 把文本存成共享目录里的时间戳文件（供被控机读取），成功后清空输入。 */
  const saveTextFile = () =>
    run("保存文本", async () => {
      const name = "clipboard-" + new Date().toISOString().replace(/[:.]/g, "-") + ".txt";
      const path = await shareWriteText(name, typeText);
      setTypeText("");
      onStatus("已保存到共享目录：" + path);
    });

  // 向被控机模拟键入；HID 端若接在本机，文字会打到本机，因此先确认。
  const sendText = () => {
    if (!typeText) return;
    if (
      !window.confirm(
        "将把文本输入到被控机当前焦点窗口。如果 CH9329 的 HID 端接在本机，文字会打到本机。确认继续？",
      )
    ) {
      return;
    }
    run("输入文本", async () => {
      const count = await ch9329TypeText(typeText);
      setTypeText("");
      onStatus("已发送 " + count + " 个字符");
    });
  };

  // 在被控机上打开 Win+R 运行框执行命令；同样先确认，避免误打到本机。
  const sendRunDialog = () => {
    if (!runCommand) return;
    if (
      !window.confirm(
        "将在被控机上打开运行框并执行：" + runCommand + "。如果 CH9329 的 HID 端接在本机，命令会打到本机。确认继续？",
      )
    ) {
      return;
    }
    run("运行框命令", async () => {
      const reports = await ch9329RunDialog(runCommand);
      onStatus("已发送运行框命令（" + reports + " 个按键报告）");
    });
  };

  /** 紧急释放所有按键，防止修饰键卡住。 */
  const releaseKeys = () =>
    run("释放按键", async () => {
      await ch9329ReleaseAll();
      onStatus("已松开所有按键");
    });

  /** 执行 AI 闭环任务；无论成败最后都释放按键。 */
  const runTask = () =>
    run("AI 闭环任务", async () => {
      try {
        const answer = await aiTask(taskPrompt, taskAllow);
        setTaskAnswer(answer);
        onStatus("AI 任务完成");
      } finally {
        // 无论成功失败都松开按键，避免修饰键卡住。
        await ch9329ReleaseAll().catch(() => undefined);
      }
    });

  /** 让视觉模型描述当前画面。 */
  const describeFrame = () =>
    run("AI 看画面", async () => {
      const answer = await aiDescribeFrame(visionPrompt);
      setVisionAnswer(answer);
      onStatus("AI 已看完画面");
    });

  /** 探测目标主机的服务端口，结果决定 RDP 按钮是否可用。 */
  const probeHost = () =>
    run("探测目标", async () => {
      const result = await probeTarget(targetHost);
      setProbeResult(result);
      onStatus("探测完成");
    });

  /** 经 WinRM 执行关机/重启等电源命令（执行前确认）。 */
  const runWinrmPower = (command: string) => {
    if (!window.confirm("将对 " + targetHost + " 执行：" + command + "，确认？")) return;
    run("电源操作", async () => {
      const output = await winrmRun(targetHost, winrmUser, winrmPassword, command);
      setWinrmOutput(output || "命令已发送");
    });
  };

  /** 经 WinRM 执行任意 PowerShell，并显示输出。 */
  const runWinrm = () =>
    run("WinRM 执行", async () => {
      const output = await winrmRun(targetHost, winrmUser, winrmPassword, winrmCommand);
      setWinrmOutput(output);
    });

  /** 启动 PXE（DHCP+TFTP），成功后按钮状态翻转。 */
  const startPxe = () =>
    run("启动 PXE", async () => {
      await pxeStart("192.168.50.1", poolStart, poolEnd, bootFile, tftpRoot);
      setPxeRunning(true);
    });

  /** 停止 PXE 服务。 */
  const stopPxe = () =>
    run("停止 PXE", async () => {
      await pxeStop();
      setPxeRunning(false);
    });

  /** 保存或清除 TOTP 密钥（空串清除），对已运行的文件服务需重启才生效。 */
  const saveTotp = () =>
    run("保存二次验证", async () => {
      await totpConfigure(totpSecret);
      setTotpSecret("");
      setTotpSaved(true);
      onStatus("二次验证密钥已保存到凭据管理器（重启文件服务后生效）");
    });

  /** 读取最近 100 条审计记录。 */
  const loadAudit = () =>
    run("加载日志", async () => {
      setAuditEntries(await auditRecent(100));
    });

  /** 先保存设置，再以当前共享目录与监听地址启动文件服务器。 */
  const startServer = () =>
    run("启动文件服务", async () => {
      await persistSettings();
      const url = await fileServerStart(shareRoot, bind);
      setServerUrl(url);
      onStatus("文件服务已启动：" + url);
    });

  /** 停止文件服务器并清空展示的 URL。 */
  const stopServer = () =>
    run("停止文件服务", async () => {
      await fileServerStop();
      setServerUrl(null);
      onStatus("文件服务已停止");
    });

  /** 保存 AI 配置：Key 交给后端（凭据管理器），其余字段写 settings.json。 */
  const saveAi = () =>
    run("保存 AI 配置", async () => {
      await aiConfigure(baseUrl, apiKey || null, model, session, usageKey || undefined);
      await persistSettings();
      setApiKey("");
      setUsageKey("");
      setKeySaved(true);
      onStatus("AI 配置已保存（密钥在 Windows 凭据管理器）");
    });

  /** 从当前 AI 接口拉取模型列表。 */
  const loadModels = () =>
    run("获取模型", async () => {
      const list = await aiModels();
      setModels(list);
      onStatus("模型列表：" + list.length + " 个");
    });

  /** 查询订阅额度；只展示 JSON 前 600 个字符。 */
  const loadUsage = () =>
    run("查询额度", async () => {
      const data = await aiUsage();
      const shown = JSON.stringify(data);
      setUsage(shown.length > 600 ? shown.slice(0, 600) + "…" : shown);
      onStatus("额度信息已更新");
    });

  /** 发送一条对话消息；先把用户消息入列，失败时仍保留已发送的历史。 */
  const sendChat = () =>
    run("发送消息", async () => {
      if (!chatInput.trim()) return;
      setBusy(true);
      const next = [...messages, { role: "user", content: chatInput }];
      setMessages(next);
      setChatInput("");
      try {
        const reply = await aiChat(next);
        setMessages([...next, { role: "assistant", content: reply }]);
      } finally {
        setBusy(false);
      }
    });

  /** 发送 Wake-on-LAN 魔术包。 */
  const wake = () =>
    run("网络唤醒", async () => {
      await wakeOnLan(mac, broadcast);
      onStatus("已发送 Wake-on-LAN 魔术包：" + mac);
    });

  /**
   * 进入 BIOS：需要 CH9329 已连接，先确认，再按计划在 8 秒内轮发
   * Del/F2/F12/Esc；每键按下 80ms、松开后补足间隔。结束总会复位发送状态。
   */
  const enterBios = async () => {
    if (!inputConnected) {
      onStatus("请先连接 CH9329 再进入 BIOS");
      return;
    }
    if (
      !window.confirm(
        "将向被控机发送 BIOS 进入键（Del/F2/F12/Esc）。如果 CH9329 的 HID 端接在本机，按键会打到本机窗口。确认继续？",
      )
    ) {
      return;
    }
    setBiosRunning(true);
    try {
      const plan = await biosEntryPlan(8);
      let elapsed = 0;
      let index = 0;
      while (elapsed < plan.durationMs) {
        const vk = plan.keys[index % plan.keys.length];
        index += 1;
        await ch9329Key(vk, true);
        await sleep(80);
        await ch9329Key(vk, false);
        await sleep(Math.max(0, plan.intervalMs - 80));
        elapsed += plan.intervalMs;
      }
      onStatus("已发送 BIOS 进入键序列，请在画面上确认");
    } catch (error) {
      onStatus("进入 BIOS 失败：" + String(error));
    } finally {
      setBiosRunning(false);
    }
  };

  return (
    <div className="settings-overlay" role="dialog" aria-modal="true" aria-label="设置">
      <div className="settings-sheet">
        <header className="settings-header">
          <h2>设置</h2>
          <button className="close-button" onClick={onClose} aria-label="关闭设置">×</button>
        </header>
        <div className="settings-tabs" role="tablist">
          {(
            [
              ["files", "文件互传"],
              ["ai", "AI 接入"],
              ["input", "文本输入"],
              ["power", "电源与 BIOS"],
              ["remote", "远程"],
              ["security", "安全"],
              ["audit", "审计日志"],
            ] as [SettingsTab, string][]
          ).map(([value, label]) => (
            <button
              key={value}
              role="tab"
              aria-selected={tab === value}
              className={tab === value ? "settings-tab active" : "settings-tab"}
              onClick={() => setTab(value)}
            >
              {label}
            </button>
          ))}
        </div>
        <div className="settings-body">
          {tab === "files" && (
            <>
              <section className="panel">
                <h2>HTTP 文件互传</h2>
                <label className="field">
                  <span>共享目录</span>
                  <input value={shareRoot} onChange={(event) => setShareRoot(event.target.value)} />
                </label>
                <label className="field">
                  <span>监听地址</span>
                  <input value={bind} onChange={(event) => setBind(event.target.value)} placeholder="192.168.50.1:8080" />
                </label>
                <div className="row">
                  <button className="primary" onClick={startServer} disabled={!!serverUrl}>启动服务</button>
                  <button onClick={stopServer} disabled={!serverUrl}>停止</button>
                </div>
                {serverUrl && (
                  <p className="meta">
                    被控机浏览器打开：<a href={serverUrl} target="_blank" rel="noreferrer">{serverUrl}</a>
                  </p>
                )}
                <p className="hint">默认只监听本机；要让被控机访问，请填写直连网线的本端地址，如 192.168.50.1:8080。</p>
              </section>
              <section className="panel">
                <h2>直连网线</h2>
                <p className="meta">主控端 192.168.50.1/24 · 被控端 192.168.50.2/24</p>
                <p className="hint">静态 IP 设置需要管理员权限，后续版本提供；可先用系统网络设置手动配置。</p>
              </section>
            </>
          )}

          {tab === "ai" && (
            <>
              <section className="panel">
                <h2>OpenCode Go / OpenAI 兼容</h2>
                <label className="field">
                  <span>接口地址</span>
                  <input value={baseUrl} onChange={(event) => setBaseUrl(event.target.value)} />
                </label>
                <label className="field">
                  <span>API Key（只存内存，不回显）</span>
                  <input
                    type="password"
                    autoComplete="off"
                    value={apiKey}
                    onChange={(event) => setApiKey(event.target.value)}
                    placeholder={keySaved ? "已保存，如需更换请输入新 Key" : "粘贴 API Key"}
                  />
                </label>
                <label className="field">
                  <span>额度查询只读 Key（可选，与推理 Key 分开）</span>
                  <input
                    type="password"
                    autoComplete="off"
                    value={usageKey}
                    onChange={(event) => setUsageKey(event.target.value)}
                    placeholder="只读 Key 只用于查询订阅额度"
                  />
                </label>
                <label className="field">
                  <span>模型</span>
                  <input value={model} onChange={(event) => setModel(event.target.value)} placeholder="模型 id" />
                </label>
                <div className="row">
                  <button onClick={saveAi}>保存配置</button>
                  <button onClick={loadModels}>获取模型</button>
                  <button onClick={loadUsage}>查询额度</button>
                </div>
                {models.length > 0 && <p className="meta">可用模型：{models.slice(0, 8).join("、")}</p>}
                {usage && <pre className="usage">{usage}</pre>}
              </section>
              <section className="panel">
                <h2>对话测试</h2>
                <div className="row">
                  <input
                    className="grow"
                    value={visionPrompt}
                    onChange={(event) => setVisionPrompt(event.target.value)}
                    placeholder="让 AI 看画面做什么…"
                  />
                  <button onClick={describeFrame}>看画面</button>
                </div>
                {visionAnswer && <pre className="usage">{visionAnswer}</pre>}
                <h2>AI 闭环任务</h2>
                <p className="hint">
                  AI 会截图（本地 OCR）并决定下一步；勾选“允许自动操作”后才会点击、输入或按键。
                </p>
                <textarea
                  value={taskPrompt}
                  onChange={(event) => setTaskPrompt(event.target.value)}
                  placeholder="例如：打开记事本，输入 hello，然后截图确认"
                />
                <label className="inline-field check">
                  <input
                    type="checkbox"
                    checked={taskAllow}
                    onChange={(event) => setTaskAllow(event.target.checked)}
                  />
                  <span>允许自动操作（点击 / 输入 / 按键）</span>
                </label>
                <button className="primary" onClick={runTask} disabled={!taskPrompt}>
                  执行
                </button>
                {taskAnswer && <pre className="usage">{taskAnswer}</pre>}
                <div className="messages">
                  {messages.length === 0 && <p className="hint">还没有消息。</p>}
                  {messages.map((message, index) => (
                    <div key={index} className={"message " + message.role}>
                      <span className="role">{message.role === "user" ? "我" : "AI"}</span>
                      <p>{message.content}</p>
                    </div>
                  ))}
                </div>
                <textarea value={chatInput} onChange={(event) => setChatInput(event.target.value)} placeholder="问点什么…" />
                <button className="primary" onClick={sendChat} disabled={busy}>发送</button>
              </section>
            </>
          )}

          {tab === "input" && (
            <>
              <section className="panel">
                <h2>向被控机输入文本</h2>
                <p className="hint">按 US 布局映射；中文等非 ASCII 字符会被跳过。发送前会二次确认。</p>
                <textarea
                  value={typeText}
                  onChange={(event) => setTypeText(event.target.value)}
                  placeholder="要输入的文本…"
                />
                <div className="row">
                  <button className="primary" onClick={sendText} disabled={!inputConnected || !typeText}>
                    发送（模拟键入）
                  </button>
                  <button onClick={saveTextFile} disabled={!typeText}>
                    保存为共享文件
                  </button>
                </div>
                <p className="hint">中文等字符无法直接键入时，保存成文件放到共享目录，再由被控机打开。</p>
                {!inputConnected && <p className="hint">先在前台连接 CH9329。</p>}
              </section>
              <section className="panel">
                <h2>运行框命令（Win+R）</h2>
                <p className="hint">用于在被控机上开启服务或运行程序；发送前会二次确认。</p>
                <div className="row">
                  <input
                    className="grow"
                    value={runCommand}
                    onChange={(event) => setRunCommand(event.target.value)}
                    placeholder="例如 service.msc 或 winrm quickconfig"
                  />
                  <button onClick={sendRunDialog} disabled={!inputConnected || !runCommand}>
                    执行
                  </button>
                </div>
              </section>
              <section className="panel">
                <h2>紧急释放</h2>
                <p className="hint">窗口失焦时也会自动松开所有按键。</p>
                <button onClick={releaseKeys} disabled={!inputConnected}>释放全部按键</button>
              </section>
            </>
          )}

          {tab === "remote" && (
            <>
              <section className="panel">
                <h2>目标主机</h2>
                <p className="hint">探测被控机可用服务：能 SSH 时用代码操作，否则 RDP，最后才回退到采集截图。</p>
                <div className="row">
                  <input
                    className="grow"
                    value={targetHost}
                    onChange={(event) => setTargetHost(event.target.value)}
                    placeholder="192.168.50.2"
                  />
                  <button onClick={probeHost}>探测</button>
                </div>
                {probeResult && (
                  <div className="row">
                    <span className={"badge" + (probeResult.rdp ? " on" : "")}>RDP</span>
                    <span className={"badge" + (probeResult.ssh ? " on" : "")}>SSH</span>
                    <span className={"badge" + (probeResult.smb ? " on" : "")}>SMB</span>
                    <span className={"badge" + (probeResult.file ? " on" : "")}>文件服务</span>
                    <span className={"badge" + (probeResult.winrm ? " on" : "")}>WinRM</span>
                  </div>
                )}
                <button
                  className="primary"
                  disabled={!probeResult?.rdp}
                  onClick={() => run("连接 RDP", () => launchRdp(targetHost))}
                >
                  连接 RDP
                </button>
              </section>
              <section className="panel">
                <h2>WinRM 代码操作</h2>
                <p className="hint">
                  在被控机上执行 PowerShell（需要被控机开启 WinRM）。密码只用于本次调用，不保存。
                </p>
                <div className="row">
                  <input className="grow" value={winrmUser} onChange={(event) => setWinrmUser(event.target.value)} placeholder="用户名（如 administrator）" />
                  <input type="password" value={winrmPassword} onChange={(event) => setWinrmPassword(event.target.value)} placeholder="密码" />
                </div>
                <textarea value={winrmCommand} onChange={(event) => setWinrmCommand(event.target.value)} placeholder="要执行的 PowerShell 命令" />
                <div className="row">
                  <button className="primary" onClick={runWinrm} disabled={!targetHost || !winrmUser || !winrmCommand}>
                    执行
                  </button>
                  <button onClick={() => runWinrmPower("shutdown /s /t 0")} disabled={!targetHost || !winrmUser}>
                    关机
                  </button>
                  <button onClick={() => runWinrmPower("shutdown /r /t 0")} disabled={!targetHost || !winrmUser}>
                    重启
                  </button>
                </div>
                {winrmOutput && <pre className="usage">{winrmOutput}</pre>}
              </section>
              <section className="panel">
                <h2>虚拟介质（U 盘）</h2>
                <p className="hint">
                  当前方案：USB 切换器 + 实体 U 盘。U 盘插在切换器上，用物理按钮在控制端和被控端之间切换；装系统、救援盘都可以这样用。
                </p>
                <label className="inline-field check">
                  <input
                    type="checkbox"
                    checked={usbSwitch}
                    onChange={(event) => setUsbSwitch(event.target.checked)}
                  />
                  <span>已连接 USB 切换器</span>
                </label>
              </section>
              <section className="panel">
                <h2>无障碍树 / 代码操作</h2>
                <p className="hint">
                  RDP 只传画面和输入，读不到对方的无障碍树。要读取 UI 树并在目标机上执行代码，需要在目标机开启
                  SSH（Windows 可安装 OpenSSH Server）或 WinRM；本机当前没有安装 SSH 服务端。
                </p>
              </section>
            </>
          )}

          {tab === "security" && (
            <section className="panel">
              <h2>文件服务二次验证（TOTP）</h2>
              <p className="hint">
                填写 base32 密钥（认证器应用的密钥）后，打开文件服务网页除了访问令牌还要输入 6 位验证码。
                留空保存则关闭。当前状态：{totpSaved ? "已启用" : "未设置"}。
              </p>
              <label className="field">
                <span>TOTP 密钥（base32）</span>
                <input
                  type="password"
                  value={totpSecret}
                  onChange={(event) => setTotpSecret(event.target.value)}
                  placeholder="例如 JBSWY3DPEHPK3PXP"
                  autoComplete="off"
                />
              </label>
              <button className="primary" onClick={saveTotp}>
                保存
              </button>
            </section>
          )}

          {tab === "audit" && (
            <section className="panel">
              <h2>审计日志</h2>
              <div className="row">
                <button onClick={loadAudit}>刷新</button>
              </div>
              <div className="audit-list">
                {auditEntries.length === 0 && <p className="hint">还没有记录，点「刷新」读取。</p>}
                {auditEntries.map((entry, index) => (
                  <div key={index} className="audit-entry">
                    <span className="audit-time">{new Date(entry.time_ms).toLocaleTimeString()}</span>
                    <span className="audit-kind">{entry.kind}</span>
                    <span>{entry.message}</span>
                  </div>
                ))}
              </div>
            </section>
          )}

          {tab === "power" && (
            <>
              <section className="panel">
                <h2>网络开机（Wake-on-LAN）</h2>
                <label className="field">
                  <span>被控机 MAC 地址</span>
                  <input value={mac} onChange={(event) => setMac(event.target.value)} placeholder="AA:BB:CC:DD:EE:FF" />
                </label>
                <label className="field">
                  <span>广播地址</span>
                  <input value={broadcast} onChange={(event) => setBroadcast(event.target.value)} />
                </label>
                <button className="primary" onClick={wake} disabled={!mac}>发送唤醒包</button>
                <p className="hint">需要在被控机 BIOS 和网卡里开启 Wake-on-LAN；直连网线即可完成唤醒。</p>
              </section>
              <section className="panel">
                <h2>进入 BIOS</h2>
                <p className="meta">开机后在 8 秒内轮流发送 Del / F2 / F12 / Esc。</p>
                <button className="primary" onClick={enterBios} disabled={biosRunning || !inputConnected}>
                  {biosRunning ? "发送中…" : "进入 BIOS"}
                </button>
                {!inputConnected && <p className="hint">先在前台连接 CH9329。</p>}
              </section>
              <section className="panel">
                <h2>网络启动（PXE）</h2>
                <p className="hint">
                  把 ipxe.efi 等引导文件放进 TFTP 目录，被控机设为网络启动；直连网线即可。
                </p>
                <div className="row">
                  <label className="field grow">
                    <span>地址池起始</span>
                    <input value={poolStart} onChange={(event) => setPoolStart(event.target.value)} />
                  </label>
                  <label className="field grow">
                    <span>地址池结束</span>
                    <input value={poolEnd} onChange={(event) => setPoolEnd(event.target.value)} />
                  </label>
                </div>
                <label className="field">
                  <span>引导文件</span>
                  <input value={bootFile} onChange={(event) => setBootFile(event.target.value)} />
                </label>
                <label className="field">
                  <span>TFTP 目录</span>
                  <input value={tftpRoot} onChange={(event) => setTftpRoot(event.target.value)} />
                </label>
                <div className="row">
                  <button className="primary" onClick={startPxe} disabled={pxeRunning}>
                    启动 PXE
                  </button>
                  <button onClick={stopPxe} disabled={!pxeRunning}>
                    停止
                  </button>
                </div>
              </section>
            </>
          )}
        </div>
      </div>
    </div>
  );
}

export default Settings;