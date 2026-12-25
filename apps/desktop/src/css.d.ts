import "react";

declare module "react" {
  // Custom properties set from components.
  // eslint-disable-next-line @typescript-eslint/consistent-type-definitions -- only an interface can be merged
  interface CSSProperties {
    "--fraction"?: number;
  }
}
