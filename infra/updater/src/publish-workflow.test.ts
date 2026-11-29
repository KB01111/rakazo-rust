import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

const workflowsDir = path.resolve(import.meta.dirname, "../../../.github/workflows");
const workflowText = readFileSync(path.join(workflowsDir, "publish-server-image.yml"), "utf8");
const publisherDir = path.resolve(workflowsDir, "../actions/publish-image");
const publisherText = readFileSync(path.join(publisherDir, "action.yml"), "utf8");
const scannerText = readFileSync(
  path.resolve(workflowsDir, "../actions/setup-trivy/action.yml"),
  "utf8",
);
interface WorkflowStep {
  id?: string;
  if?: string;
  uses?: string;
  "continue-on-error"?: boolean;
  env?: Record<string, string>;
  name?: string;
  run?: string;
  with?: Record<string, unknown>;
}
interface WorkflowJob {
  if?: string;
  needs?: string | string[];
  outputs?: Record<string, string>;
  uses?: string;
  "runs-on"?: string;
  permissions?: Record<string, string>;
  strategy?: {
    matrix?: {
      arch?: string[];
      image?: string[];
      include?: Array<Record<string, string>>;
      tag?: string[];
    };
  };
  steps: WorkflowStep[];
  concurrency?: { group: string; queue?: string; "cancel-in-progress": boolean };
}

const workflow = parse(workflowText) as {
  concurrency: { group: string; "cancel-in-progress": string };
  on: Record<string, { branches?: string[]; paths?: string[]; tags?: string[] } | null>;
  jobs: {
    validate: WorkflowJob;
    build: WorkflowJob;
    "build-depot": WorkflowJob;
    publish: WorkflowJob;
  };
};
const dependencySecurity = parse(
  readFileSync(path.join(workflowsDir, "dependency-security.yml"), "utf8"),
) as {
  jobs: {
    "image-tags": WorkflowJob;
    "published-images": WorkflowJob;
  };
};
const ci = parse(readFileSync(path.join(workflowsDir, "ci.yml"), "utf8")) as {
  concurrency: { group: string; "cancel-in-progress": string };
  jobs: Record<string, WorkflowJob>;
};
const suites = parse(readFileSync(path.join(workflowsDir, "test-suites.yml"), "utf8")) as {
  jobs: Record<string, WorkflowJob>;
};
const publisher = parse(publisherText) as { runs: { steps: WorkflowStep[] } };
const publicationAction = "./.github/actions/publish-image";

describe("server image publish workflow", () => {
  it("builds every architecture natively instead of emulating arm64", () => {
    expect(workflowText).not.toContain("setup-qemu-action");
    const build = workflow.jobs.build;
    expect(build["runs-on"]).toContain("matrix.runner");
    expect(build.strategy?.matrix?.arch).toEqual(["amd64", "arm64"]);
    const runners = Object.fromEntries(
      (build.strategy?.matrix?.include ?? [])
        .filter((entry) => entry.arch !== undefined)
        .map((entry) => [entry.arch, entry.runner]),
    );
    expect(runners).toEqual({ amd64: "ubuntu-latest", arm64: "ubuntu-24.04-arm" });
  });

  it("publishes Depot images in their build job and combines native architecture builds separately", () => {
    const depot = workflow.jobs["build-depot"];
    expect(depot.steps.some((step) => step.uses === publicationAction)).toBe(true);
    expect(depot.steps.some((step) => step.uses?.startsWith("actions/upload-artifact@"))).toBe(
      false,
    );
    expect(depot.permissions?.attestations).toBe("write");
    const publish = workflow.jobs.publish;
    expect(publish.needs).toEqual(["build"]);
    expect(publish.if).toContain("needs.build.result == 'success'");
    expect(publish.steps.some((step) => step.uses === publicationAction)).toBe(true);
    expect(publish.permissions?.attestations).toBe("write");
    expect(workflowText).toContain("push-by-digest=true");
    const manifest = publisher.runs.steps.findIndex((step) =>
      step.run?.includes('"$ACTION_PATH/publish.sh"'),
    );
    const attest = publisher.runs.steps.findIndex((step) =>
      step.uses?.startsWith("actions/attest-build-provenance@"),
    );
    expect(manifest).toBeGreaterThanOrEqual(0);
    expect(attest).toBeGreaterThan(manifest);
  });

  it("builds on Depot only when the repository names a project, and never for pull requests", () => {
    const depot = workflow.jobs["build-depot"];
    expect(depot.if).toBe("github.event_name != 'pull_request' && vars.DEPOT_PROJECT_ID != ''");
    expect(workflow.jobs.build.if).toContain("github.event_name != 'pull_request'");
    expect(workflow.jobs.build.if).toContain("vars.DEPOT_PROJECT_ID == ''");
    expect(depot.permissions?.["id-token"]).toBe("write");
    // biome-ignore lint/suspicious/noTemplateCurlyInString: this is the literal workflow expression
    expect(workflowText).toContain("project: ${{ vars.DEPOT_PROJECT_ID }}");
  });

  it("rebuilds on GitHub's runners when a Depot build fails", () => {
    const depot = workflow.jobs["build-depot"];
    const build = depot.steps.find((step) => step.uses?.startsWith("depot/build-push-action@"));
    expect(build?.id).toBe("build");
    expect(build?.["continue-on-error"]).toBe(true);
    // Every step after the Depot build either reports its outcome or runs only on success.
    const after = depot.steps.slice(depot.steps.indexOf(build as WorkflowStep) + 1);
    for (const step of after.filter((step) => step.id !== "depot")) {
      expect(step.if).toContain("steps.build.outcome == 'success'");
    }
    expect(Object.keys(depot.outputs ?? {}).sort()).toEqual([
      "api-health",
      "app",
      "computer",
      "edge",
      "updater",
    ]);
    const fallback = workflow.jobs.build;
    expect(fallback.needs).toEqual(["build-depot"]);
    expect(fallback.if).toContain("!cancelled()");
    expect(fallback.if).toContain("contains(needs.build-depot.outputs.*, 'failed')");
  });

  it("builds and publishes the edge and api-health build targets", () => {
    for (const job of [
      workflow.jobs.validate,
      workflow.jobs.build,
      workflow.jobs["build-depot"],
      workflow.jobs.publish,
    ]) {
      const names = (job.strategy?.matrix?.include ?? []).map((entry) => entry.name);
      expect(names).toContain("edge");
      expect(names).toContain("api-health");
    }
    for (const job of [workflow.jobs.validate, workflow.jobs.build, workflow.jobs["build-depot"]]) {
      const include = job.strategy?.matrix?.include ?? [];
      expect(include.find((entry) => entry.name === "edge")?.target).toBe("edge");
      expect(include.find((entry) => entry.name === "api-health")?.target).toBe("api-health");
      const build = job.steps.find(
        (step) =>
          step.uses?.startsWith("docker/build-push-action@") ||
          step.uses?.startsWith("depot/build-push-action@"),
      );
      expect(build?.with?.target).toBe("$" + "{{ matrix.target }}");
    }
  });

  it("selects the release tag for original images and the moving edge tag for the new images", () => {
    const tags = dependencySecurity.jobs["image-tags"];
    // biome-ignore lint/suspicious/noTemplateCurlyInString: literal GitHub Actions expression
    expect(tags.outputs?.release).toBe("${{ steps.tags.outputs.release }}");
    const select = tags.steps.find((step) => step.id === "tags");
    expect(select?.run).toContain('echo "release=$release"');
    expect(select?.run).not.toContain('["edge", .tag_name]');

    const matrix = dependencySecurity.jobs["published-images"].strategy?.matrix;
    expect(matrix?.image).toEqual(["app", "computer", "updater", "edge", "api-health"]);
    expect(matrix?.arch).toEqual(["amd64", "arm64"]);
    expect(matrix?.tag).toBeUndefined();
    const tagFor = Object.fromEntries(
      (matrix?.include ?? []).map((entry) => [entry.image, entry.tag]),
    );
    // biome-ignore lint/suspicious/noTemplateCurlyInString: literal GitHub Actions expression
    const release = "${{ needs.image-tags.outputs.release || 'edge' }}";
    expect(tagFor).toEqual({
      app: release,
      computer: release,
      updater: release,
      edge: "edge",
      "api-health": "edge",
    });
    const published = dependencySecurity.jobs["published-images"];
    const presence = published.steps.find((step) => step.id === "presence");
    expect(presence?.run).toContain("docker manifest inspect");
    expect(presence?.run).toContain("2>&1 >/dev/null");
    expect(presence?.run).toContain("no such manifest");
    expect(presence?.run).toContain("manifest unknown");
    expect(presence?.run).toContain("not found");
    expect(presence?.run).toContain("404");
    expect(presence?.run).toContain("::warning::");
    expect(presence?.run).toContain("::error::");
    expect(presence?.run).toContain("exit 1");
    expect(presence?.run).toContain("GITHUB_STEP_SUMMARY");
    expect(presence?.run).not.toContain(">/dev/null 2>&1");
    const scan = published.steps.find((step) => step.name === "Scan published image");
    expect(scan?.if).toBe("steps.presence.outputs.present == 'true'");
    expect(scan?.env?.IMAGE_REF).toBe(
      // biome-ignore lint/suspicious/noTemplateCurlyInString: literal GitHub Actions expression
      "ghcr.io/kb01111/rakazo/${{ matrix.image }}:${{ matrix.tag }}",
    );
    const retain = published.steps.find((step) => step.name === "Retain image security reports");
    expect(retain?.if).toContain("steps.presence.outputs.present == 'true'");
  });

  it("validates Rust edge and API changes for pull requests", () => {
    const paths = workflow.on.pull_request?.paths ?? [];
    for (const expected of [
      "rust/api/**",
      "rust/api/Cargo.lock",
      "rust/api/Cargo.toml",
      "rust/edge/**",
      "rust/edge/Cargo.lock",
      "rust/edge/Cargo.toml",
    ]) {
      expect(paths).toContain(expected);
    }
  });

  it("checks credentials before publishing Depot tags or making native digests available", () => {
    const nativeSteps = workflow.jobs.build.steps;
    const nativeScan = nativeSteps.findIndex((step) =>
      step.run?.includes("check-image.sh /tmp/rootfs.tar"),
    );
    const upload = nativeSteps.findIndex((step) =>
      step.uses?.startsWith("actions/upload-artifact@"),
    );
    expect(nativeScan).toBeGreaterThanOrEqual(0);
    const nativeBuild = nativeSteps.find((step) => step.id === "build");
    expect(nativeBuild?.with?.outputs).toContain("type=tar,dest=/tmp/rootfs.tar");
    expect(upload).toBeGreaterThan(nativeScan);
    const depotSteps = workflow.jobs["build-depot"].steps;
    const depotScan = depotSteps.findIndex((step) => step.run?.includes("check-image.sh"));
    const publish = depotSteps.findIndex((step) => step.uses === publicationAction);
    expect(depotScan).toBeGreaterThanOrEqual(0);
    expect(depotSteps[depotScan]?.run).toContain("for platform in linux/amd64 linux/arm64; do");
    expect(publish).toBeGreaterThan(depotScan);
  });

  it("publishes main from ci.yml so the production deploy waits for its image", () => {
    expect(workflow.on.push?.branches).toBeUndefined();
    expect(workflow.on).toHaveProperty("workflow_call");
    const publish = ci.jobs["publish-server-image"];
    expect(publish?.uses).toBe("./.github/workflows/publish-server-image.yml");
    expect(publish?.if).toBe("github.event_name == 'push' && github.ref == 'refs/heads/main'");
    expect(ci.jobs["deploy-production"]?.needs).toEqual(["tests", "publish-server-image"]);
    expect(ci.jobs["publish-mobile-update"]?.needs).toBe("tests");
    expect(ci.jobs.tests?.uses).toBe("./.github/workflows/test-suites.yml");
  });

  it("lets main revisions validate independently and retains pending release work", () => {
    for (const concurrency of [ci.concurrency, workflow.concurrency]) {
      expect(concurrency.group).toContain("github.run_id");
      expect(concurrency.group).toContain("github.event.pull_request.number");
      // biome-ignore lint/suspicious/noTemplateCurlyInString: literal GitHub Actions expression
      expect(concurrency["cancel-in-progress"]).toBe("${{ github.event_name == 'pull_request' }}");
    }
    for (const job of [
      ci.jobs["deploy-production"],
      ci.jobs["publish-mobile-update"],
      workflow.jobs["build-depot"],
      workflow.jobs.publish,
    ]) {
      expect(job?.concurrency?.queue).toBe("max");
      expect(job?.concurrency?.["cancel-in-progress"]).toBe(false);
    }
  });

  it("lets only the newest waiting main revision replace a queued one, never a running one", () => {
    const locks = [
      suites.jobs["static-checks"],
      suites.jobs["unit-tests-shard"],
      suites.jobs["unit-tests-processes"],
      suites.jobs["test-integration-shard"],
      ci.jobs["publish-server-image"],
    ].map((job) => job?.concurrency);
    expect(new Set(locks.map((lock) => lock?.group)).size).toBe(locks.length);
    for (const lock of locks) {
      expect(lock?.group).toMatch(/main/);
      expect(lock?.queue).toBeUndefined();
      expect(lock?.["cancel-in-progress"]).toBeUndefined();
    }
    // Release prerequisites start with their run, so they reach these locks in push order and an
    // older revision cannot replace a newer one that is already waiting.
    for (const name of ["tests", "publish-server-image"]) {
      expect(ci.jobs[name]?.needs, name).toBeUndefined();
    }
    for (const name of [
      "static-checks",
      "unit-tests-shard",
      "unit-tests-processes",
      "test-integration-shard",
    ]) {
      expect(suites.jobs[name]?.needs, name).toBeUndefined();
    }
  });

  it("keeps pull requests read-only and external actions pinned to a commit", () => {
    const validate = workflow.jobs.validate;
    expect(validate.if).toBe("github.event_name == 'pull_request'");
    expect(validate.permissions).toEqual({ contents: "read" });
    expect(workflow.jobs.publish.if).toContain("github.event_name != 'pull_request'");
    const build = validate.steps.find((step) => step.uses?.startsWith("docker/build-push-action@"));
    expect(build?.with?.push).toBe(false);
    // biome-ignore lint/suspicious/noTemplateCurlyInString: literal GitHub Actions cache scope
    const cacheScope = "scope=pr-${{ github.event.pull_request.number }}-${{ matrix.name }}";
    expect(build?.with?.["cache-from"]).toContain(cacheScope);
    expect(build?.with?.["cache-to"]).toContain(cacheScope);
    for (const text of [workflowText, publisherText, scannerText]) {
      for (const match of text.matchAll(/uses:\s+([^\s#]+)/g)) {
        if (match[1] === publicationAction || match[1] === "./.github/actions/setup-trivy")
          continue;
        expect(match[1], match[1]).toMatch(/@[0-9a-f]{40}$/);
      }
    }
  });
});
