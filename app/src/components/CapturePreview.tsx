import { useEffect, useRef } from "react";
import { captureFrame } from "../lib/api";

interface Props {
  running: boolean;
  width: number;
  height: number;
  format: string;
  onPointer?: (nx: number, ny: number, buttons: number, movementX: number, movementY: number) => void;
  onWheel?: (buttons: number, deltaY: number) => void;
  onFps?: (fps: number) => void;
  onKey?: (vk: number, pressed: boolean) => void;
}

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

export function CapturePreview({ running, width, height, format, onPointer, onKey, onWheel, onFps }: Props) {
  const canvasRef = useRef<HTMLCanvasElement>(null);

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

    let cancelled = false;
    let lastError = "";
    let frames = 0;
    let lastTick = performance.now();
    const supported = format === "YUYV";

    const loop = async () => {
      while (!cancelled) {
        try {
          const buffer = await captureFrame();
          if (cancelled) break;
          if (supported) {
            // YUYV 每个 4 字节恰好是 RGBA 纹理的一个像素（宽高各一半）。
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

    return () => {
      cancelled = true;
      gl.deleteTexture(texture);
      gl.deleteBuffer(quad);
      gl.deleteProgram(program);
      gl.deleteShader(vertex);
      gl.deleteShader(fragment);
    };
  }, [running, width, height, format, onFps]);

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
        event.currentTarget.focus();
        pointer(event);
      }}
      onMouseUp={pointer}
      onWheel={(event) => {
        if (!onWheel || !running) return;
        event.preventDefault();
        onWheel(event.buttons, event.deltaY);
      }}
      onKeyDown={(event) => {
        if (!onKey || !running) return;
        event.preventDefault();
        onKey(event.keyCode, true);
      }}
      onKeyUp={(event) => {
        if (!onKey || !running) return;
        event.preventDefault();
        onKey(event.keyCode, false);
      }}
    />
  );
}