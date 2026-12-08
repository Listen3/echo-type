import { useEffect, useRef, useState } from "react";

interface OverlayTextProps {
  text: string;
  maxLines: number;
  fontSize?: number;
  fontFamily?: string;
  color: string;
  opacity?: number;
  canClick: boolean;
  title?: string;
  onClick?: () => void;
}

export function OverlayText({
  text,
  maxLines,
  fontSize = 13,
  fontFamily,
  color,
  opacity = 1,
  canClick,
  title,
  onClick,
}: OverlayTextProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const [hasOverflow, setHasOverflow] = useState(false);

  const lines = Math.max(1, Math.min(5, maxLines));
  const clampedSize = Math.max(11, Math.min(20, fontSize));
  const lineHeight = Math.round(clampedSize * 1.48);

  useEffect(() => {
    const el = scrollRef.current;
    if (!el) {
      setHasOverflow(false);
      return;
    }

    if (lines === 1) {
      const overflow = el.scrollWidth > el.clientWidth + 2;
      setHasOverflow(overflow);
      if (overflow) {
        el.scrollLeft = el.scrollWidth;
      }
    } else {
      const overflow = el.scrollHeight > el.clientHeight + 2;
      setHasOverflow(overflow);
      if (overflow) {
        el.scrollTop = el.scrollHeight;
      }
    }
  }, [text, lines, clampedSize, fontFamily]);

  const maskImage = hasOverflow
    ? lines === 1
      ? "linear-gradient(to right, transparent 0%, black 16px, black 100%)"
      : "linear-gradient(to bottom, transparent 0%, black 12px, black 100%)"
    : undefined;

  if (lines === 1) {
    return (
      <div
        ref={scrollRef}
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => {
          if (canClick && onClick) onClick();
        }}
        title={title}
        className={`min-w-0 flex-1 whitespace-nowrap overflow-x-auto no-scrollbar transition-opacity ${
          canClick ? "cursor-pointer" : "cursor-default"
        }`}
        style={{
          fontSize: `${clampedSize}px`,
          lineHeight: `${lineHeight}px`,
          fontFamily,
          color,
          opacity,
          maskImage,
          WebkitMaskImage: maskImage,
        }}
      >
        {text}
      </div>
    );
  }

  return (
    <div
      ref={scrollRef}
      onMouseDown={(e) => e.preventDefault()}
      onClick={() => {
        if (canClick && onClick) onClick();
      }}
      title={title}
      className={`min-w-0 flex-1 overflow-y-auto no-scrollbar whitespace-pre-wrap break-words transition-opacity ${
        canClick ? "cursor-pointer" : "cursor-default"
      }`}
      style={{
        fontSize: `${clampedSize}px`,
        lineHeight: `${lineHeight}px`,
        fontFamily,
        maxHeight: `${lines * lineHeight}px`,
        color,
        opacity,
        maskImage,
        WebkitMaskImage: maskImage,
      }}
    >
      {text}
    </div>
  );
}
