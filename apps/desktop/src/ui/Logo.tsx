import logo from "../assets/logo.png";

type Props = { size?: number; className?: string };

/** The app's logo. */
export function Logo({ size = 24, className }: Props) {
  return <img src={logo} width={size} height={size} className={className} alt="Better Record" draggable={false} />;
}
