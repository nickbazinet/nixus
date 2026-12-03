import { User } from "lucide-react";
import { cn } from "@/lib/utils";
import type { UserAvatar } from "@/lib/types";

interface AccountAvatarProps {
  /** `null`/`undefined` both mean "no picture", and both render the placeholder. */
  readonly avatar: UserAvatar | null | undefined;
  readonly premium: boolean;
  /** Tailwind size utility for the round frame, e.g. `size-6` or `size-20`. */
  readonly sizeClassName: string;
  /**
   * Accessible name for the picture. Pass `""` wherever the enclosing control already names the
   * account — a repeated name is noise, not information.
   */
  readonly alt: string;
  readonly imageTestId: string;
  readonly placeholderTestId: string;
  /** Name the placeholder's initials are drawn from. Without one it shows a person glyph. */
  readonly name?: string | null;
}

/** "Nick Bazinet" -> "NB"; "nick@x.com" -> "N". At most two letters, always upper-case. */
export function initialsOf(name: string | null | undefined): string {
  const words = (name ?? "")
    .split("@")[0]
    .split(/[\s._-]+/)
    .filter(Boolean);
  const letters =
    words.length >= 2 ? `${words[0][0]}${words[words.length - 1][0]}` : (words[0]?.[0] ?? "");
  return letters.toLocaleUpperCase();
}

/**
 * The account's face, round, at whatever size the surface needs — and the single place the
 * entitlement ring is derived.
 *
 * Shared rather than inlined twice for the reason `usePremiumEntitlementState` is shared: the
 * account trigger and `/profile` both paint this, and two components each deciding when the ring
 * appears is two chances to disagree, with the dangerous direction being an avatar that keeps
 * claiming the plan after the menu has stopped.
 *
 * The ring is the Nixus logo gradient, drawn by a wrapper rather than a border: `border-color`
 * cannot take a gradient, and a `border-image` would square off the circle. The wrapper pads the
 * face by 2px, so the face is the same number of pixels either way and only the outer footprint
 * grows by 4px — an entitled account never gets a visibly SMALLER picture than an unentitled one.
 * `data-premium` stays on the face, which is what surfaces assert against.
 *
 * A missing picture renders the charte's gradient monogram — the account's initials, or a person
 * glyph when there is no name. That disc is itself the logo gradient, so an entitled one carries a
 * 1px inset card-coloured edge: without that gap the ring would vanish into the fill.
 */
export function AccountAvatar({
  avatar,
  premium,
  sizeClassName,
  alt,
  imageTestId,
  placeholderTestId,
  name,
}: AccountAvatarProps) {
  const face =
    avatar === null || avatar === undefined ? (
      <span
        aria-hidden="true"
        className={cn(
          sizeClassName,
          "@container inline-grid shrink-0 place-items-center rounded-full bg-logo-gradient font-display font-bold",
          premium && "ring-1 ring-inset ring-card",
        )}
        data-testid={placeholderTestId}
        data-premium={premium ? "true" : undefined}
      >
        {initialsOf(name) ? (
          <span className="text-[38cqw] leading-none text-white">{initialsOf(name)}</span>
        ) : (
          <User className="size-[55%] text-white" strokeWidth={2} />
        )}
      </span>
    ) : (
      <img
        src={`data:${avatar.mime_type};base64,${avatar.image_base64}`}
        alt={alt}
        className={cn(sizeClassName, "rounded-full object-cover")}
        data-testid={imageTestId}
        data-premium={premium ? "true" : undefined}
      />
    );

  if (!premium) return face;

  return (
    <span
      className="inline-flex shrink-0 rounded-full bg-logo-gradient p-0.5"
      data-slot="avatar-ring"
    >
      {face}
    </span>
  );
}
