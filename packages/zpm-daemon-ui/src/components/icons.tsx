import logoUrl from '../assets/logo.svg';

type IconProps = {className?: string, size?: number};

function Svg({className, size = 16, children, strokeWidth = 1.5}: IconProps & {children: React.ReactNode, strokeWidth?: number}) {
  return (
    <svg
      width={size}
      height={size}
      viewBox={`0 0 16 16`}
      fill={`none`}
      stroke={`currentColor`}
      strokeWidth={strokeWidth}
      strokeLinecap={`round`}
      strokeLinejoin={`round`}
      className={className}
      aria-hidden={true}
    >
      {children}
    </svg>
  );
}

/** The yarn ball of the website, painted with the current text color. */
export function YarnLogo({className, size = 20}: IconProps) {
  return (
    <span
      aria-hidden={true}
      className={`inline-block shrink-0 bg-current ${className ?? ``}`}
      style={{
        width: size,
        height: size,
        maskImage: `url("${logoUrl}")`,
        maskSize: `contain`,
        maskRepeat: `no-repeat`,
        maskPosition: `center`,
        WebkitMaskImage: `url("${logoUrl}")`,
        WebkitMaskSize: `contain`,
        WebkitMaskRepeat: `no-repeat`,
        WebkitMaskPosition: `center`,
      }}
    />
  );
}

export function PlayIcon(props: IconProps) {
  return (
    <Svg {...props}>
      <path d={`M5 3.2v9.6l7.6-4.8z`} fill={`currentColor`} />
    </Svg>
  );
}

export function StopIcon(props: IconProps) {
  return (
    <Svg {...props}>
      <rect x={`4`} y={`4`} width={`8`} height={`8`} rx={`1.4`} fill={`currentColor`} />
    </Svg>
  );
}

export function RestartIcon(props: IconProps) {
  return (
    <Svg {...props}>
      <path d={`M13 8a5 5 0 1 1-1.6-3.7`} />
      <path d={`M13 2.5v3h-3`} />
    </Svg>
  );
}

export function SearchIcon(props: IconProps) {
  return (
    <Svg {...props}>
      <circle cx={`7`} cy={`7`} r={`4.5`} />
      <path d={`M10.5 10.5 14 14`} />
    </Svg>
  );
}

export function MoonIcon(props: IconProps) {
  return (
    <Svg {...props} strokeWidth={1.4}>
      <path d={`M13 9.5A5 5 0 1 1 6.5 3 4 4 0 0 0 13 9.5Z`} fill={`currentColor`} />
    </Svg>
  );
}

export function SunIcon(props: IconProps) {
  return (
    <Svg {...props} strokeWidth={1.4}>
      <circle cx={`8`} cy={`8`} r={`2.8`} fill={`currentColor`} />
      <path d={`M8 1.5v1.6M8 12.9v1.6M1.5 8h1.6M12.9 8h1.6M3.4 3.4l1.1 1.1M11.5 11.5l1.1 1.1M3.4 12.6l1.1-1.1M11.5 4.5l1.1-1.1`} />
    </Svg>
  );
}

export function PowerIcon(props: IconProps) {
  return (
    <Svg {...props}>
      <path d={`M8 2v5.5`} />
      <path d={`M4.6 4.2a5 5 0 1 0 6.8 0`} />
    </Svg>
  );
}

export function ChevronIcon(props: IconProps) {
  return (
    <Svg {...props}>
      <path d={`m6 4 4 4-4 4`} />
    </Svg>
  );
}

export function InfinityIcon(props: IconProps) {
  return (
    <Svg {...props} strokeWidth={1.4}>
      <path d={`M8 8c-1.3-1.6-2.3-2.6-3.6-2.6a2.6 2.6 0 0 0 0 5.2C5.7 10.6 6.7 9.6 8 8Zm0 0c1.3 1.6 2.3 2.6 3.6 2.6a2.6 2.6 0 0 0 0-5.2C10.3 5.4 9.3 6.4 8 8Z`} />
    </Svg>
  );
}

export function TerminalIcon(props: IconProps) {
  return (
    <Svg {...props}>
      <rect x={`1.8`} y={`2.8`} width={`12.4`} height={`10.4`} rx={`2`} />
      <path d={`m4.6 6.2 2 1.8-2 1.8M8.4 10h3`} />
    </Svg>
  );
}

export function HistoryIcon(props: IconProps) {
  return (
    <Svg {...props}>
      <path d={`M2.5 8a5.5 5.5 0 1 0 1.7-4`} />
      <path d={`M2.3 2.5v2.6h2.6`} />
      <path d={`M8 5v3.2l2 1.3`} />
    </Svg>
  );
}

export function GridIcon(props: IconProps) {
  return (
    <Svg {...props}>
      <rect x={`2.5`} y={`2.5`} width={`4.5`} height={`4.5`} rx={`1`} />
      <rect x={`9`} y={`2.5`} width={`4.5`} height={`4.5`} rx={`1`} />
      <rect x={`2.5`} y={`9`} width={`4.5`} height={`4.5`} rx={`1`} />
      <rect x={`9`} y={`9`} width={`4.5`} height={`4.5`} rx={`1`} />
    </Svg>
  );
}

export function ArrowDownIcon(props: IconProps) {
  return (
    <Svg {...props}>
      <path d={`M8 3v10M4 9l4 4 4-4`} />
    </Svg>
  );
}

export function TrashIcon(props: IconProps) {
  return (
    <Svg {...props}>
      <path d={`M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.6 8.5h5.8l.6-8.5`} />
    </Svg>
  );
}

export function CloseIcon(props: IconProps) {
  return (
    <Svg {...props}>
      <path d={`M4 4l8 8M12 4l-8 8`} />
    </Svg>
  );
}

export function AlertIcon(props: IconProps) {
  return (
    <Svg {...props}>
      <path d={`M8 2.2 14.3 13H1.7z`} />
      <path d={`M8 6.5v3M8 11.3v.1`} />
    </Svg>
  );
}

export function FolderIcon(props: IconProps) {
  return (
    <Svg {...props}>
      <path d={`M2 4.5c0-.6.4-1 1-1h3l1.4 1.5H13c.6 0 1 .4 1 1V12c0 .6-.4 1-1 1H3c-.6 0-1-.4-1-1z`} />
    </Svg>
  );
}
