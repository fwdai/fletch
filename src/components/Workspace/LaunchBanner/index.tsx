import type { AgentRecord } from "@/api";
import { needsSignIn } from "@/helpers/signIn";
import { CrashBanner } from "./CrashBanner";
import { SignInBanner } from "./SignInBanner";

/** What an agent resting in `error` shows under its header, by what the
 *  failure is (`AgentRecord.error_kind`): a sign-in the user has to make gets
 *  the sign-in; anything else, a host too old to say included, is a failure
 *  of the process and gets the reason and a Resume. */
export function LaunchBanner({ agent }: { agent: AgentRecord }) {
  return needsSignIn(agent) ? <SignInBanner agent={agent} /> : <CrashBanner agent={agent} />;
}
