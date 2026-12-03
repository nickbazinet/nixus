import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { OnboardingBudgetStep } from "@/components/onboarding/OnboardingBudgetStep";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const completeMutate = vi.fn();
let groups: Array<{ id: number; name: string }> = [];

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock("sonner", () => ({ toast: { error: () => {}, success: () => {} } }));
vi.mock("@/components/shared/MoneyInput", () => ({ MoneyInput: () => null }));
vi.mock("@/contexts/ValuesVisibilityContext", () => ({ useMaskProps: () => ({}) }));
vi.mock("@/components/onboarding/OnboardingStarterTemplate", () => ({
  OnboardingStarterTemplate: () => <div data-testid="onboarding-starter-template" />,
}));
vi.mock("@/hooks/useBudget", () => ({
  useBudgetGroups: () => ({ data: groups }),
  useBudgetCategories: () => ({ data: [] }),
  useCreateBudgetGroup: () => ({ mutate: vi.fn() }),
  useCreateBudgetCategory: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useBudgetTemplates", () => ({
  useSystemTemplates: () => ({ isPending: false, data: [{ id: "starter" }] }),
}));
vi.mock("@/hooks/useOnboardingStatus", () => ({
  useCompleteOnboarding: () => ({ mutate: completeMutate }),
}));

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  groups = [];
  completeMutate.mockReset();
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("OnboardingBudgetStep", () => {
  it("offers the template with the scratch choice beside it", () => {
    act(() => root.render(<OnboardingBudgetStep />));
    expect(container.querySelector("[data-testid='onboarding-starter-template']")).not.toBeNull();
    expect(container.querySelector("[data-testid='onboarding-start-from-scratch']")).not.toBeNull();
  });

  it("starting from scratch removes the template, shows 'Add group' and persists the choice", () => {
    act(() => root.render(<OnboardingBudgetStep />));
    act(() => {
      (
        container.querySelector("[data-testid='onboarding-start-from-scratch']") as HTMLElement
      ).click();
    });
    expect(container.querySelector("[data-testid='onboarding-starter-template']")).toBeNull();
    expect(container.querySelector("[data-testid='add-group-button']")).not.toBeNull();
    expect(completeMutate).toHaveBeenCalledTimes(1);
  });
});
