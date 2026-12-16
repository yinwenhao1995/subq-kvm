import { useEffect, useState } from "react";
import "./App.css";
import { CapturePreview } from "./components/CapturePreview";
import Settings from "./components/Settings";
import {
  captureDevices,
  captureOcr,
  captureSnapshot,
  captureStart,
  captureStats,
  captureStop,
  ch9329Connect,
  ch9329Disconnect,
  ch9329Key,
  ch9329KeyRepeat,
  ch9329Mouse,
  ch9329MouseRel,
  ch9329Ports,
  ch9329Wheel,
  ch9329ReleaseAll,
  hookStart,
  remoteMode,
  setRemoteMode,
  type CameraEntry,
  type CaptureInfo,
  type FrameStats,
} from "./lib/api";

function App() {
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [status, setStatus] = useState("就绪");

  const [cameras, setCameras] = useState<CameraEntry[]>([]);
  const [cameraIndex, setCameraIndex] = useState(0);
  const [captureInfo, setCaptureInfo] = useState<CaptureInfo | null>(null);

  const [ports, setPorts] = useState<string[]>([]);
  const [port, setPort] = useState("");
  const [chipInfo, setChipInfo] = useState<string | null>(null);
  const [relativeMouse, setRelativeMouse] = useState(false);
  const [fps, setFps] = useState(0);
  const [stats, setStats] = useState<FrameStats | null>(null);
  const [ocrText, setOcrText] = useState("");
  const [remote, setRemote] = useState(false);

  useEffect(() => {
    // 采集期间每 2 秒刷新画面统计，及时发现 BIOS/引导阶段。
    if (!captureInfo) return;
    const timer = setInterval(() => {
      captureStats().then(setStats).catch(() => undefined);
    }, 2000);
    return () => clearInterval(timer);
  }, [captureInfo]);

  useEffect(() => {
    // 热键可以在后端切换远程模式，界面每秒同步一次。
    const timer = setInterval(() => {
      remoteMode().then(setRemote).catch(() => undefined);
    }, 1000);
    return () => clearInterval(timer);
  }, []);

  useEffect(() => {
    // 窗口失焦时松开所有按键，避免修饰键卡住。
    const release = () => {
      ch9329ReleaseAll().catch(() => undefined);
    };
    window.addEventListener("blur", release);
    return () => window.removeEventListener("blur", release);
  }, []);

  useEffect(() => {
    captureDevices()
      .then(setCameras)
      .catch((error) => setStatus(String(error)));
    ch9329Ports()
      .then((list) => {
        setPorts(list);
        if (list.length > 0) setPort(list[0]);
      })
      .catch((error) => setStatus(String(error)));
  }, []);

  const run = async (label: string, action: () => Promise<unknown>) => {
    try {
      await action();
    } catch (error) {
      setStatus(label + "失败：" + String(error));
    }
  };

  const startCapture = () =>
    run("开始采集", async () => {
      const info = await captureStart(cameraIndex);
      setCaptureInfo(info);
      setFps(0);
      captureStats().then(setStats).catch(() => undefined);
      setStatus("画面已连接：" + info.width + "×" + info.height + " " + info.format);
    });

  const stopCapture = () =>
    run("停止采集", async () => {
      await captureStop();
      setCaptureInfo(null);
      setFps(0);
      setStats(null);
      setStatus("画面已停止");
    });

  const connectInput = () =>
    run("连接键鼠", async () => {
      const info = await ch9329Connect(port);
      setChipInfo(info);
      setStatus("CH9329 已连接：" + port);
    });

  const disconnectInput = () =>
    run("断开键鼠", async () => {
      await ch9329ReleaseAll();
      await ch9329Disconnect();
      setChipInfo(null);
      setStatus("CH9329 已断开");
    });

  const snapshot = () =>
    run("截图", async () => {
      const path = await captureSnapshot();
      setStatus("截图已保存：" + path);
    });

  const toggleRemote = () =>
    run("切换远程模式", async () => {
      const next = !remote;
      if (next) {
        await hookStart();
      }
      await setRemoteMode(next);
      if (!next) {
        await ch9329ReleaseAll();
      }
      setRemote(next);
      setStatus(
        next
          ? "远程输入：键鼠已转发给被控机（Ctrl+Alt+F12 切回本地）"
          : "本地输入模式",
      );
    });

  const runOcr = () =>
    run("OCR 识别", async () => {
      const text = await captureOcr("doc");
      setOcrText(text);
      setStatus("OCR 完成：" + text.length + " 字");
    });

  const releaseAll = () =>
    run("释放按键", async () => {
      await ch9329ReleaseAll();
      setStatus("已松开所有按键");
    });

  // BIOS/引导界面下绝对鼠标通常无效，自动改用相对鼠标。
  const effectiveRelative = relativeMouse || stats?.screen === "boot";

  const biosKey = (vk: number) =>
    run("BIOS 按键", async () => {
      const times = await ch9329KeyRepeat(vk, 10, 300);
      setStatus("已连发按键 " + times + " 次");
    });

  const pointer = (
    nx: number,
    ny: number,
    buttons: number,
    movementX: number,
    movementY: number,
  ) => {
    if (!captureInfo) return;
    if (effectiveRelative) {
      const clamp = (value: number) => Math.max(-127, Math.min(127, Math.round(value)));
      ch9329MouseRel(buttons, clamp(movementX), clamp(movementY)).catch((error) =>
        setStatus(String(error)),
      );
      return;
    }
    ch9329Mouse(
      Math.round(nx * captureInfo.width),
      Math.round(ny * captureInfo.height),
      buttons,
      captureInfo.width,
      captureInfo.height,
    ).catch((error) => setStatus(String(error)));
  };

  const wheel = (buttons: number, deltaY: number) => {
    ch9329Wheel(buttons, deltaY > 0 ? -1 : 1).catch((error) => setStatus(String(error)));
  };

  const toggleFullscreen = () => {
    if (document.fullscreenElement) {
      document.exitFullscreen().catch((error) => setStatus(String(error)));
    } else {
      document.documentElement.requestFullscreen().catch((error) => setStatus(String(error)));
    }
  };

  const key = (vk: number, pressed: boolean) => {
    ch9329Key(vk, pressed).catch((error) => setStatus(String(error)));
  };

  return (
    <div className="app">
      <header className="topbar">
        <div className="brand">
          <h1>USB KVM</h1>
          <span className="tagline">采集 · 键鼠 · 文件 · AI</span>
        </div>
        <div className="topbar-right">
          <div className="pills">
            <span className={"pill " + (captureInfo ? "on" : "")}>画面{captureInfo ? "已连接" : "未连接"}</span>
            <span className={"pill " + (chipInfo ? "on" : "")}>键鼠{chipInfo ? "已连接" : "未连接"}</span>
          </div>
          <button className="icon-button" onClick={() => setSettingsOpen(true)}>设置</button>
        </div>
      </header>

      <div className="controlbar">
        <label className="inline-field">
          <span>采集卡</span>
          <select value={cameraIndex} onChange={(event) => setCameraIndex(Number(event.target.value))}>
            {cameras.map((camera) => (
              <option key={camera.index} value={camera.index}>{camera.name}</option>
            ))}
          </select>
        </label>
        <button className="primary" onClick={startCapture} disabled={!!captureInfo}>开始采集</button>
        <button onClick={stopCapture} disabled={!captureInfo}>停止</button>
        <span className="divider" />
        <label className="inline-field">
          <span>串口</span>
          <select value={port} onChange={(event) => setPort(event.target.value)}>
            {ports.map((item) => (
              <option key={item} value={item}>{item}</option>
            ))}
          </select>
        </label>
        <button className="primary" onClick={connectInput} disabled={!port || !!chipInfo}>连接键鼠</button>
        <button onClick={disconnectInput} disabled={!chipInfo}>断开</button>
        <button onClick={releaseAll} disabled={!chipInfo}>释放按键</button>
        <label className="inline-field check">
          <input
            type="checkbox"
            checked={relativeMouse}
            onChange={(event) => setRelativeMouse(event.target.checked)}
          />
          <span>相对鼠标</span>
        </label>
        <button onClick={toggleFullscreen}>全屏</button>
        <button className={remote ? "primary" : ""} onClick={toggleRemote}>
          {remote ? "远程输入（开）" : "远程输入"}
        </button>
        <button onClick={snapshot} disabled={!captureInfo}>截图</button>
        <button onClick={runOcr} disabled={!captureInfo}>OCR</button>
        {chipInfo && <span className="meta">芯片 {chipInfo}</span>}
      </div>

      <main className="main">
        <section className="stage">
          {captureInfo ? (
            <CapturePreview
              running
              width={captureInfo.width}
              height={captureInfo.height}
              format={captureInfo.format}
              onPointer={pointer}
              onKey={key}
              onWheel={wheel}
              onFps={setFps}
            />
          ) : (
            <div className="stage-empty">
              <p>还没有画面</p>
              <p className="hint">选择采集卡并点击「开始采集」。</p>
            </div>
          )}
          {stats?.screen === "boot" && (
            <div className="row bios-row">
              <span className="meta">BIOS 阶段，可连发：</span>
              {([
                ["Del", 0x2E],
                ["F2", 0x71],
                ["F12", 0x7B],
                ["Esc", 0x1B],
              ] as [string, number][]).map(([label, vk]) => (
                <button key={label} onClick={() => biosKey(vk)} disabled={!chipInfo}>
                  {label}
                </button>
              ))}
            </div>
          )}
          <div className="stage-info">
            {captureInfo
              ? captureInfo.width +
                "×" +
                captureInfo.height +
                " · " +
                captureInfo.format +
                " · " +
                fps.toFixed(0) +
                " fps" +
                (stats
                  ? " · 亮度 " + stats.mean.toFixed(0) + "/方差 " + stats.variance.toFixed(0)
                  : "") +
                (stats?.screen === "boot"
                  ? " · ⚠ 启动阶段：可用 BIOS 按键"
                  : stats?.screen === "blank"
                    ? " · 无信号/黑屏"
                    : "")
              : "无信号"}
          </div>
          {ocrText && <pre className="usage ocr-output">{ocrText}</pre>}
        </section>
      </main>

      <footer className="statusbar">{status}</footer>

      {settingsOpen && (
        <Settings inputConnected={!!chipInfo} onStatus={setStatus} onClose={() => setSettingsOpen(false)} />
      )}
    </div>
  );
}

export default App;