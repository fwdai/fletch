import type { Invoke } from "../invoke";
import type { DetectedConfig, EnvFileKeys, ProjectRunConfig, RunStateSnapshot } from "../types/run";

export const runApi = (invoke: Invoke) => ({
  /** `turnEnded` marks a start the app makes by itself because the agent
   *  finished a turn: the host then does nothing for a project with no run
   *  command, where a start asked for would still run its setup. */
  runStart: (agentId: string, turnEnded?: boolean) =>
    invoke<void>("run_start", { agentId, turnEnded }),
  runStop: (agentId: string) => invoke<void>("run_stop", { agentId }),
  runState: (agentId: string) => invoke<RunStateSnapshot>("run_state", { agentId }),
  detectRunConfig: (agentId: string) => invoke<DetectedConfig[]>("detect_run_config", { agentId }),
  projectRunConfig: (repoPath: string) =>
    invoke<ProjectRunConfig>("project_run_config", { repoPath }),
  readEnvFileKeys: (repoPath: string) => invoke<EnvFileKeys>("read_env_file_keys", { repoPath }),
  getEnvOverride: (projectId: string, key: string) =>
    invoke<string | null>("get_env_override", { projectId, key }),
  setEnvOverride: (projectId: string, key: string, value: string) =>
    invoke<void>("set_env_override", { projectId, key, value }),
  clearEnvOverride: (projectId: string, key: string) =>
    invoke<void>("clear_env_override", { projectId, key }),
});
