// 文件：app/src/components/CapturePreview.tsx
// 职责：采集画面预览。持续向后端取原始帧，用 WebGL 在 GPU 上把 YUYV 转成 RGB
// 并绘制到 canvas；同时把鼠标、滚轮、键盘事件换算成归一化坐标/按键回调。
// 说明：只支持 YUYV 格式的 GPU 预览，其它格式只打印一次警告（仍继续取帧，
// 避免队列堆积）。帧率每 500ms 统计一次。

import { useEffect, useRef } from "react";
import { captureFrame } from "../lib/api";

/** 预览组件的属性；回调都可省略，省略时对应输入被忽略。 */
interface Props {
  /** 是否正在采集；false 时不取帧。 */
  running: boolean;
  /** 画面宽度（像素），同时决定 canvas 尺寸。 */
  width: number;
  /** 画面高度（像素）。 */
  height: number;
  /** 后端返回的像素格式名，目前只有 "YUYV" 能预览。 */
  format: string;
  /** 鼠标事件：归一化坐标、按键掩码与相对位移。 */
  onPointer?: (nx: number, ny: number, buttons: number, movementX: number, movementY: number) => void;
  /** 滚轮事件：按键掩码与浏览器 deltaY。 */
  onWheel?: (buttons: number, deltaY: number) => void;
  /** 每 500ms 上报一次实测帧率。 */
  onFps?: (fps: number) => void;
  /** 键盘事件：Windows 虚拟键码与按下/松开。 */
  onKey?: (vk: number, pressed: boolean) => void;
}

// 顶点着色器：两个三角形覆盖整个视口，pos 已是裁剪空间坐标。
const VERTEX = `
attribute vec2 pos;
void main() {
  gl_Position = vec4(pos, 0.0, 1.0);
}`;

// YUYV 4:2:2 -> RGB，GPU 完成颜色转换。
const FRAGMENT = `
precision mediump float;
uniform sampler2D frame;
uniform vec2 resolution;
void main() {
  float x = floor(gl_FragCoord.x);
  float y = resolution.y - 1.0 - floor(gl_FragCoord.y);
  float pair = floor(x / 2.0);
  vec2 uv = vec2((pair + 0.5) / (resolution.x / 2.0), (y + 0.5) / resolution.y);
  vec4 t = texture2D(frame, uv);
  float luma = mod(x, 2.0) < 1.0 ? t.r : t.b;
  float u = t.g - 0.5;
  float v = t.a - 0.5;
  float r = luma + 1.402 * v;
  float g = luma - 0.344136 * u - 0.714136 * v;
  float b = luma + 1.772 * u;
  gl_FragColor = vec4(r, g, b, 1.0);
}`;

/**
 * 编译一个着色器。
 * @param gl WebGL 上下文
 * @param type 顶点或片元着色器
 * @param source GLSL 源码
 * @returns 编译成功的 shader；失败时打印日志、删除对象并返回 null
 */
function compile(gl: WebGLRenderingContext, type: number, source: string) {
  const shader = gl.createShader(type);
  if (!shader) return null;
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    console.error(gl.getShaderInfoLog(shader));
    gl.deleteShader(shader);
    return null;
  }
  return shader;
}

/**
 * 采集画面预览组件。
 *
 * props 见 {@link Props}。关键交互：鼠标移动/按键换算成被控端坐标后交给
 * onPointer，滚轮阻止默认滚动后交给 onWheel，键盘阻止默认行为后交给 onKey
 * （用 keyCode 作为虚拟键码）。
 */
export function CapturePreview({ running, width, height, format, onPointer, onKey, onWheel, onFps }: Props) {
  const canvasRef = useRef<HTMLCanvasElement>(null);

  // 采集期间建立 WebGL 管线并循环取帧；依赖变化或卸载时清理全部 GL 资源。
  useEffect(() => {
    if (!running || width === 0 || height === 0) return;
    const canvas = canvasRef.current;
    if (!canvas) return;
    canvas.width = width;
    canvas.height = height;
    const gl = canvas.getContext("webgl", { antialias: false, depth: false });
    if (!gl) {
      console.error("WebGL 不可用");
      return;
    }

    const vertex = compile(gl, gl.VERTEX_SHADER, VERTEX);
    const fragment = compile(gl, gl.FRAGMENT_SHADER, FRAGMENT);
    const program = gl.createProgram();
    if (!vertex || !fragment || !program) return;
    gl.attachShader(program, vertex);
    gl.attachShader(program, fragment);
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      console.error(gl.getProgramInfoLog(program));
      return;
    }
    gl.useProgram(program);

    const quad = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, quad);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
    const pos = gl.getAttribLocation(program, "pos");
    gl.enableVertexAttribArray(pos);
    gl.vertexAttribPointer(pos, 2, gl.FLOAT, false, 0, 0);
    gl.uniform2f(gl.getUniformLocation(program, "resolution"), width, height);

    const texture = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);

    // cancelled 让异步循环在组件卸载后立刻停下；lastError 保证不支持的
    // 格式只警告一次，而不是每帧刷屏。
    let cancelled = false;
    let lastError = "";
    let frames = 0;
    let lastTick = performance.now();
    const supported = format === "YUYV";

    // 串行取帧：每帧都等待后端返回并绘制完成后才取下一帧，天然限速，
    // 不会因为后端慢而堆积请求。出错时等 500ms 再试；每轮结束等下一帧显示。
    const loop = async () => {
      while (!cancelled) {
        try {
          const buffer = await captureFrame();
          if (cancelled) break;
          if (supported) {
            // YUYV 每个 4 字节恰好是 RGBA 纹理的一个像素（宽高各一半）。
            // 片元着色器再按像素位置取出 Y0/Y1 与 U/V 还原 RGB。
            gl.texImage2D(
              gl.TEXTURE_2D,
              0,
              gl.RGBA,
              width / 2,
              height,
              0,
              gl.RGBA,
              gl.UNSIGNED_BYTE,
              new Uint8Array(buffer),
            );
            gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
            frames += 1;
            const now = performance.now();
            if (now - lastTick >= 500) {
              onFps?.((frames * 1000) / (now - lastTick));
              frames = 0;
              lastTick = now;
            }
          } else if (lastError !== "unsupported") {
            lastError = "unsupported";
            console.warn("暂不支持预览的采集格式:", format);
          }
        } catch (error) {
          if (cancelled) break;
          console.error("采集帧失败:", error);
          await new Promise((resolve) => setTimeout(resolve, 500));
        }
        await new Promise(requestAnimationFrame);
      }
    };
    void loop();

    // 清理：先置取消标志，再删除纹理、缓冲、程序和着色器，避免泄漏。
    return () => {
      cancelled = true;
      gl.deleteTexture(texture);
      gl.deleteBuffer(quad);
      gl.deleteProgram(program);
      gl.deleteShader(vertex);
      gl.deleteShader(fragment);
    };
  }, [running, width, height, format, onFps]);

  // 把鼠标位置换算成 0..1 的归一化坐标（超出画布时截断），并附上按键与位移。
  const pointer = (event: React.MouseEvent<HTMLCanvasElement>) => {
    if (!onPointer || !running) return;
    const rect = event.currentTarget.getBoundingClientRect();
    const nx = (event.clientX - rect.left) / rect.width;
    const ny = (event.clientY - rect.top) / rect.height;
    onPointer(
      Math.min(1, Math.max(0, nx)),
      Math.min(1, Math.max(0, ny)),
      event.buttons,
      event.movementX,
      event.movementY,
    );
  };

  return (
    <canvas
      ref={canvasRef}
      className="capture-canvas"
      tabIndex={0}
      onMouseMove={pointer}
      onMouseDown={(event) => {
        // 点击画布时先让它获得焦点，后续键盘事件才会派发到这里。
        event.currentTarget.focus();
        pointer(event);
      }}
      onMouseUp={pointer}
      onWheel={(event) => {
        if (!onWheel || !running) return;
        // 阻止页面滚动，滚轮只用于发给被控机。
        event.preventDefault();
        onWheel(event.buttons, event.deltaY);
      }}
      onKeyDown={(event) => {
        if (!onKey || !running) return;
        // 阻止浏览器快捷键（如 Tab、F5），按键全部转发给被控机。
        event.preventDefault();
        onKey(event.keyCode, true);
      }}
      onKeyUp={(event) => {
        if (!onKey || !running) return;
        // 与 keydown 对称：阻止默认行为并上报松开。
        event.preventDefault();
        onKey(event.keyCode, false);
      }}
    />
  );
}