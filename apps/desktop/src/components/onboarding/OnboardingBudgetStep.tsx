import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useForm, Controller } from "react-hook-form";
import { toast } from "sonner";
import { Plus, Tag, Wallet } from "lucide-react";
import { Button, Card, CardContent, IconChip, Input, Label, Money } from "@nixus/shared";
import { MoneyInput } from "@/components/shared/MoneyInput";
import { OnboardingStarterTemplate } from "@/components/onboarding/OnboardingStarterTemplate";
import { useMaskProps } from "@/contexts/ValuesVisibilityContext";
import {
  useCreateBudgetGroup,
  useCreateBudgetCategory,
  useBudgetGroups,
  useBudgetCategories,
} from "@/hooks/useBudget";
import { useSystemTemplates } from "@/hooks/useBudgetTemplates";
import { useCompleteOnboarding } from "@/hooks/useOnboardingStatus";
import type { BudgetGroup } from "@/lib/types";

interface GroupFormData {
  name: string;
}

interface CategoryFormData {
  name: string;
  target_cents: number;
}

function GroupCategoryList({ group }: { group: BudgetGroup }) {
  const { t } = useTranslation();
  const maskProps = useMaskProps();
  const { data: categories = [] } = useBudgetCategories(group.id);
  const createCategory = useCreateBudgetCategory();
  const [showCatForm, setShowCatForm] = useState(false);

  const {
    register,
    handleSubmit,
    control,
    reset,
    formState: { errors },
  } = useForm<CategoryFormData>({
    defaultValues: { name: "", target_cents: 0 },
    mode: "onBlur",
  });

  const nameId = `cat-name-${group.id}`;
  const targetId = `cat-target-${group.id}`;

  const onSubmitCategory = (data: CategoryFormData) => {
    createCategory.mutate(
      { group_id: group.id, name: data.name, target_cents: data.target_cents },
      {
        onSuccess: () => {
          toast.success(t("budget.categoryAdded", { name: data.name }));
          reset();
          setShowCatForm(false);
        },
        onError: () => toast.error(t("budget.categoryAddFailed")),
      }
    );
  };

  return (
    <div className="space-y-2">
      {categories.length === 0 && !showCatForm && (
        <p className="text-caption text-ink-dim">{t("onboarding.groupEmpty")}</p>
      )}
      {categories.map((cat) => (
        <div
          key={cat.id}
          className="flex items-center justify-between gap-3 border-b border-line py-2.5 last:border-b-0"
        >
          <span className="min-w-0 truncate text-label text-ink">{cat.name}</span>
          <Money
            cents={cat.target_cents}
            className="money shrink-0 text-label text-ink"
            {...maskProps}
          />
        </div>
      ))}
      {showCatForm ? (
        <form
          onSubmit={handleSubmit(onSubmitCategory)}
          className="space-y-2 rounded-md border border-line bg-page p-3"
        >
          <div className="space-y-1">
            <Label htmlFor={nameId} required>
              {t("budget.categoryName")}
            </Label>
            <Input
              id={nameId}
              placeholder={t("budget.categoryNamePlaceholder")}
              autoFocus
              required
              aria-required="true"
              aria-invalid={errors.name !== undefined || undefined}
              aria-describedby={errors.name ? `${nameId}-error` : undefined}
              {...register("name", { required: t("budget.nameRequired") })}
            />
            {errors.name && (
              <p id={`${nameId}-error`} className="text-caption text-over-ink" role="alert">
                {errors.name.message}
              </p>
            )}
          </div>
          <div className="space-y-1">
            <Label htmlFor={targetId} required>
              {t("budget.monthlyTarget")}
            </Label>
            <Controller
              name="target_cents"
              control={control}
              rules={{ validate: (v) => v > 0 || t("budget.targetRequired") }}
              render={({ field }) => (
                <MoneyInput
                  id={targetId}
                  value={field.value}
                  onChange={field.onChange}
                  onBlur={field.onBlur}
                  aria-invalid={errors.target_cents !== undefined || undefined}
                />
              )}
            />
            {errors.target_cents && (
              <p
                id={`${targetId}-error`}
                className="text-caption text-over-ink"
                role="alert"
              >
                {errors.target_cents.message}
              </p>
            )}
          </div>
          <div className="flex gap-2">
            <Button type="submit" size="sm">
              {t("budget.saveCategory")}
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => {
                reset();
                setShowCatForm(false);
              }}
            >
              {t("common.cancel")}
            </Button>
          </div>
        </form>
      ) : (
        <Button
          variant="outline"
          size="sm"
          onClick={() => setShowCatForm(true)}
          data-testid={`add-category-btn-${group.id}`}
        >
          <Plus className="size-3.5" aria-hidden="true" /> {t("budget.addCategory")}
        </Button>
      )}
    </div>
  );
}

export function OnboardingBudgetStep() {
  const { t } = useTranslation();
  const { data: groups = [] } = useBudgetGroups();
  const createGroup = useCreateBudgetGroup();
  const starterTemplates = useSystemTemplates();
  const [showGroupForm, setShowGroupForm] = useState(false);
  const [showManualPath, setShowManualPath] = useState(false);
  const completeOnboarding = useCompleteOnboarding();

  const starterTemplateId = starterTemplates.data?.[0]?.id;
  // Hidden only while the starter choice is still unknown: once there is no template to
  // offer, or the user already has groups, the manual path is the whole step and must not
  // sit behind a click.
  const manualPathVisible =
    showManualPath ||
    groups.length > 0 ||
    (!starterTemplates.isPending && starterTemplateId === undefined);

  const {
    register,
    handleSubmit,
    reset,
    formState: { errors },
  } = useForm<GroupFormData>({
    defaultValues: { name: "" },
    mode: "onBlur",
  });

  // Persisted like every other onboarding flag (`onboarding_completed`): otherwise a reload, or
  // the `/` gate, would see an empty budget with no flag and offer the template all over again.
  const handleStartFromScratch = () => {
    setShowManualPath(true);
    completeOnboarding.mutate(undefined, {
      onError: () => toast.error(t("toast.saveFailed")),
    });
  };

  const onSubmitGroup = (data: GroupFormData) => {
    createGroup.mutate(data.name, {
      onSuccess: () => {
        toast.success(t("budget.groupCreated", { name: data.name }));
        reset();
        setShowGroupForm(false);
      },
      onError: () => toast.error(t("budget.groupCreateFailed")),
    });
  };

  return (
    <div className="flex flex-col gap-grid-gap" data-testid="onboarding-budget-step">
      <div className="flex items-start gap-4">
        <IconChip icon={Wallet} size="lg" />
        <div className="min-w-0">
          <h2 className="font-display text-h1 text-ink">{t("onboarding.budgetTitle")}</h2>
          <p className="mt-1 text-caption text-ink-dim">
            {t("onboarding.budgetDescription")}
          </p>
          <p className="mt-1 text-caption text-ink-faint">{t("onboarding.editableLater")}</p>
        </div>
      </div>

      {/* The template is the alternative to the manual path, never an addition to it: once the
        * user chose to start from scratch it must be gone, not rendered
        * above the empty form. */}
      {starterTemplateId !== undefined && !showManualPath && (
        <OnboardingStarterTemplate templateId={starterTemplateId} />
      )}

      {!manualPathVisible && (
        <div data-testid="onboarding-budget-scratch-choice">
          <Button
            variant="outline"
            onClick={handleStartFromScratch}
            data-testid="onboarding-start-from-scratch"
          >
            {t("onboarding.starterTemplateScratchAction")}
          </Button>
          <p className="mt-1 text-caption text-ink-faint">
            {t("onboarding.starterTemplateScratchHint")}
          </p>
        </div>
      )}

      {manualPathVisible && (
        <>
          {groups.map((group) => (
            <Card key={group.id} flush>
              <div className="flex items-center gap-3 border-b border-line px-card-pad py-4">
                <IconChip icon={Tag} size="sm" />
                <h3 className="min-w-0 flex-1 font-display text-h3 text-ink">
                  {group.name}
                </h3>
              </div>
              <div className="px-card-pad py-4">
                <GroupCategoryList group={group} />
              </div>
            </Card>
          ))}

          {showGroupForm ? (
            <Card>
              <CardContent>
                <form onSubmit={handleSubmit(onSubmitGroup)} className="space-y-2">
                  <div className="space-y-1">
                    <Label htmlFor="onboarding-group-name" required>
                      {t("budget.groupName")}
                    </Label>
                    <Input
                      id="onboarding-group-name"
                      placeholder={t("budget.groupNamePlaceholder")}
                      autoFocus
                      required
                      aria-required="true"
                      aria-invalid={errors.name !== undefined || undefined}
                      aria-describedby={
                        errors.name ? "onboarding-group-name-error" : undefined
                      }
                      {...register("name", { required: t("budget.groupNameRequired") })}
                    />
                    {errors.name && (
                      <p
                        id="onboarding-group-name-error"
                        className="text-caption text-over-ink"
                        role="alert"
                      >
                        {errors.name.message}
                      </p>
                    )}
                  </div>
                  <div className="flex gap-2">
                    <Button type="submit" size="sm">
                      {t("budget.saveGroup")}
                    </Button>
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      onClick={() => {
                        reset();
                        setShowGroupForm(false);
                      }}
                    >
                      {t("common.cancel")}
                    </Button>
                  </div>
                </form>
              </CardContent>
            </Card>
          ) : (
            <Button
              variant="outline"
              onClick={() => setShowGroupForm(true)}
              data-testid="add-group-button"
            >
              <Plus className="size-4" aria-hidden="true" /> {t("budget.addGroup")}
            </Button>
          )}
        </>
      )}
    </div>
  );
}
