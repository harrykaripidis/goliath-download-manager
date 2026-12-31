import logoMark from "../assets/logo-mark.svg";

export function BrandMark({ size = 28, className = "" }: { size?: number; className?: string }) {
  return (
    <img
      src={logoMark}
      width={size}
      height={size}
      alt=""
      aria-hidden="true"
      draggable={false}
      className={`brand-mark ${className}`.trim()}
    />
  );
}

export function BrandWord({ className = "", dragRegion = false }: { className?: string; dragRegion?: boolean }) {
  return (
    <span className={`brand-word ${className}`.trim()} {...(dragRegion ? { "data-tauri-drag-region": true } : {})}>
      Goliath
    </span>
  );
}
