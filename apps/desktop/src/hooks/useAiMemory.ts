import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { queryKeys } from "@/lib/constants";

export interface AiMemoryStatus {
  enabled: boolean;
  count: number;
}

/**
 * Whether the assistants remember between conversations, and how many notes they hold. Counted
 * from the open dataset, so a household view reads its own notes. A note saved or forgotten in a
 * chat invalidates it, which is what keeps the Settings count honest.
 */
export function useAiMemoryStatus() {
  return useQuery({
    queryKey: queryKeys.aiMemoryStatus,
    queryFn: () => invoke<AiMemoryStatus>("get_ai_memory_status"),
    retry: false,
  });
}

/** Turning memory off stops notes being sent and removes the memory tools. It deletes nothing. */
export function useSetAiMemoryEnabled() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (enabled: boolean) => invoke<void>("set_ai_memory_enabled", { enabled }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.aiMemoryStatus });
    },
  });
}

/** "Forget everything": every note, shared and per assistant. Never gated. */
export function useForgetAiMemories() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: () => invoke<void>("forget_all_ai_memories"),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.aiMemoryStatus });
    },
  });
}
