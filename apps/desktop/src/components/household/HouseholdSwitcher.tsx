import { useRef } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { House } from "lucide-react";
import { focusRing } from "@nixus/shared";
import { AccountAvatar } from "@/components/auth/AccountAvatar";
import { useActiveProfile } from "@/hooks/useDatasets";
import {
  useHouseholdSwitcher,
  type HouseholdContext,
} from "@/hooks/useHousehold";
import { useUserAvatar } from "@/hooks/useProfile";
import { useHouseholdPartnerName } from "@/hooks/useShareWithHousehold";
import { useCompletedMoveToasts } from "@/hooks/useHouseholdMove";
import { deriveProfileSource } from "@/lib/profileSource";
import { cn } from "@/lib/utils";

/** The two options, in the order the mockups put them: Me first, the household second. */
const OPTIONS = ["me", "household"] as const satisfies readonly HouseholdContext[];

function optionClass(checked: boolean) {
  return cn(
    "flex min-h-target-min cursor-pointer items-center gap-2 rounded-full border border-transparent px-3 py-1.5 text-label whitespace-nowrap transition-colors",
    // Depth is the `--bg` -> `--card` tonal step plus a 1px `--line` hairline (tokens.css rule 4);
    // `--shadow-float` has exactly four consumers and a pill in a track is not one of them.
    checked ? "border-line bg-card text-ink" : "text-ink-dim hover:text-ink",
    focusRing
  );
}

/**
 * The header context switcher: `Me | <household name>` (FR-35, mockups `01-hh-today` /
 * `07-p-today`).
 *
 * ALWAYS MOUNTED, and that is a contract rather than a convenience: it is how a member reaches
 * their household from wherever they are, so it cannot live on one surface. The cost is that
 * `household_status` is invoked on load everywhere — which is why every Playwright spec's Tauri
 * mock answers it (docs/project-context.md's always-mounted-component rule), and why a rejected
 * invoke degrades to rendering NOTHING here instead of to an error state.
 *
 * A non-member renders nothing at all rather than a disabled control: there is no household to
 * switch to, and a dimmed pill would advertise a feature with no way in. Settings › Household is
 * the discovery path (Story 36.10).
 *
 * A real `radiogroup` rather than two links or a `PillTabs`: the two options are one choice with
 * one answer, the answer is "which ledger is open" rather than "which page am I on", and the
 * pattern brings the arrow-key behaviour and the announced checked state with it. Selection
 * follows focus, as the radio-group pattern requires — with only two options an arrow press IS the
 * request to be on the other side.
 */
export function HouseholdSwitcher() {
  const { t } = useTranslation();
  const switcher = useHouseholdSwitcher();
  const activeProfile = useActiveProfile();
  const source = deriveProfileSource(activeProfile.data);
  // The account menu beside it reads the same key with the same source, so sharing its cache entry
  // is what keeps the always-mounted switcher from adding an invoke of its own (D11) — and it is
  // gated on there being a switcher at all, so a shell with no household asks for nothing extra.
  const avatar = useUserAvatar({
    sourceKey: source.source_key,
    enabled: switcher.visible,
  });
  const refs = useRef<Partial<Record<HouseholdContext, HTMLButtonElement | null>>>({});
  // Story 39.4's "<Item> is now in <household>" toast. Mounted HERE because the switcher is the
  // one always-mounted household surface: a move finishes on the publisher's cycle, which may be
  // minutes after the dialog that started it was closed and whatever page it was on left.
  useCompletedMoveToasts();

  if (!switcher.visible) return null;

  // The hot swap can fail on a dataset that will not open or migrate — the same failure the picker
  // toasts — and without this the rejection is an unhandled promise and the pill just looks dead.
  const choose = (option: HouseholdContext) =>
    switcher.select(option, () => toast.error(t("household.switchFailed")));

  const move = (to: HouseholdContext) => {
    refs.current[to]?.focus();
    choose(to);
  };

  const onKeyDown = (event: React.KeyboardEvent, option: HouseholdContext) => {
    const index = OPTIONS.indexOf(option);
    switch (event.key) {
      case "ArrowRight":
      case "ArrowDown":
        event.preventDefault();
        move(OPTIONS[(index + 1) % OPTIONS.length]);
        return;
      case "ArrowLeft":
      case "ArrowUp":
        event.preventDefault();
        move(OPTIONS[(index - 1 + OPTIONS.length) % OPTIONS.length]);
        return;
      case "Home":
        event.preventDefault();
        move(OPTIONS[0]);
        return;
      case "End":
        event.preventDefault();
        move(OPTIONS[OPTIONS.length - 1]);
        return;
      // Space activates the focused option; `Enter` is not bound by the pattern, but a radio the
      // user has arrowed onto is already selected, so both would be no-ops anyway.
      case " ":
        event.preventDefault();
        choose(option);
        return;
      default:
    }
  };

  const label = (option: HouseholdContext) =>
    option === "me" ? t("household.switchToMe") : switcher.householdName;

  return (
    <div
      role="radiogroup"
      aria-label={t("household.switcherLabel")}
      aria-busy={switcher.pending || undefined}
      className="inline-flex items-center gap-1 rounded-full bg-track p-1"
      data-testid="household-switcher"
    >
      {OPTIONS.map((option) => {
        const checked = switcher.context === option;
        // Only Me can be unresolvable: the household option comes from the status that made this
        // control visible in the first place.
        const unavailable = option === "me" && !switcher.canSwitchToMe;
        return (
          <button
            key={option}
            ref={(node) => {
              refs.current[option] = node;
            }}
            type="button"
            role="radio"
            aria-checked={checked}
            // Roving tab index: the group is ONE tab stop, and it is the selected option that
            // receives focus when a keyboard user tabs in.
            tabIndex={checked ? 0 : -1}
            disabled={unavailable}
            aria-disabled={unavailable || undefined}
            onClick={() => choose(option)}
            onKeyDown={(event) => onKeyDown(event, option)}
            className={optionClass(checked)}
            data-testid={`household-switcher-${option}`}
          >
            {option === "me" ? (
              <AccountAvatar
                avatar={avatar.data}
                premium={false}
                sizeClassName="size-5"
                // Decorative: the option's own text names it.
                alt=""
                imageTestId="household-switcher-me-avatar"
                placeholderTestId="household-switcher-me-monogram"
              />
            ) : (
              <House
                className="icon-gradient size-4 shrink-0"
                strokeWidth={1.75}
                aria-hidden="true"
              />
            )}
            <span className="truncate max-w-[12rem]">{label(option)}</span>
            {option === "household" && switcher.syncActive ? (
              // Reinforcement only: `sync.stateSyncing` is the words, carried by the rail's own
              // always-mounted indicator, so nothing here is colour-only.
              <span
                aria-hidden="true"
                className="size-2 shrink-0 rounded-full bg-good"
                data-testid="household-switcher-sync-dot"
              />
            ) : null}
          </button>
        );
      })}
    </div>
  );
}

/**
 * The household's face beside the member's own, which is what makes the header read as two people
 * rather than one while the shared ledger is open (mockup `01-hh-today`).
 *
 * Rendered only in household view, and only as a SECOND avatar: the account menu beside it keeps
 * owning the member's own picture, so there is still exactly one control that opens the account.
 */
export function HouseholdHeaderAvatars() {
  const switcher = useHouseholdSwitcher();
  // The PARTNER, from the `household_me` roster — mockup `01-hh-today`'s cluster is two PEOPLE
  // (`N + E`), not a person and a house. 36.9 drew the household's own monogram because no local
  // command exposed the member list; 36.10's `household_me` does, so this closes that open item.
  // The household name stays the fallback: a roster that has not arrived, a partner who has not
  // accepted and a removed member all leave nobody to name, and a blank avatar would read as a
  // loading state that never finishes.
  const partnerName = useHouseholdPartnerName();

  if (!switcher.visible || switcher.context !== "household") return null;

  const name = partnerName ?? switcher.householdName;

  return (
    // Negative margin so the two overlap, as the mockup's cluster does. Not a control: the
    // switcher to its left is how the household is opened, and the picture is decorative — the
    // switcher already names the household on screen.
    <span
      className="-mr-2 flex items-center"
      title={name}
      data-testid="household-header-avatar"
    >
      <AccountAvatar
        avatar={null}
        premium={false}
        sizeClassName="size-9"
        alt=""
        imageTestId="household-header-avatar-image"
        placeholderTestId="household-header-avatar-monogram"
        name={name}
      />
    </span>
  );
}
