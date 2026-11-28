// Synthetic integration-claims rows shared by the topology and Caddy-preview gates. One
// transaction, one statement, and idempotent ids keep a rerun against a kept stack from
// duplicating or half-seeding the cases.
import type { Compose } from "./topology-compose.js";

export const INTEGRATION_CLAIMS_SEED = `
INSERT INTO plugin_submissions
  (id, email, name, website, description, status, claim, "reviewedAt", "updatedAt")
VALUES
  ('topology-claim-pending', 'pending@rakazo.test', 'Topology Pending',
   'https://pending.rakazo.test', 'Synthetic pending claim.', 'pending', 'topology-pending',
   TIMESTAMP '2026-01-05 00:00:00', TIMESTAMP '2026-01-05 00:00:00'),
  ('topology-claim-old', 'old@rakazo.test', 'Topology Old',
   'https://old.rakazo.test', 'Synthetic older approved claim.', 'approved', 'topology-claims',
   TIMESTAMP '2026-01-01 00:00:00', TIMESTAMP '2026-01-01 00:00:00'),
  ('topology-claim-new', 'new@rakazo.test', 'Topology New',
   'https://new.rakazo.test', 'Synthetic newer approved claim.', 'approved', 'topology-claims',
   TIMESTAMP '2026-01-02 00:00:00', TIMESTAMP '2026-01-02 00:00:00'),
  ('topology-claim-no-website', 'no-website@rakazo.test', 'Topology No Website',
   NULL, 'Synthetic approved claim without a website.', 'approved', 'topology-no-website',
   TIMESTAMP '2026-01-03 00:00:00', TIMESTAMP '2026-01-03 00:00:00'),
  ('topology-claim-no-claim', 'no-claim@rakazo.test', 'Topology No Claim',
   'https://no-claim.rakazo.test', 'Synthetic approved submission without a claim.', 'approved', NULL,
   TIMESTAMP '2026-01-04 00:00:00', TIMESTAMP '2026-01-04 00:00:00')
ON CONFLICT (id) DO NOTHING;
`;

export function seedIntegrationClaims(compose: Compose) {
  compose(
    [
      "exec",
      "-T",
      "postgres",
      "psql",
      "-U",
      "rakazo",
      "-d",
      "rakazo",
      "--single-transaction",
      "--set",
      "ON_ERROR_STOP=1",
      "--command",
      INTEGRATION_CLAIMS_SEED,
    ],
    true,
    60_000,
  );
}

/**
 * The preview phases run in one-off containers that Compose tends to give the same network address.
 * An exhausted sign-in bucket from an earlier phase would answer 429 before the next phase proves
 * anything, so each phase starts from an empty disposable rate-limit table. It still proves ten
 * attempts allowed and the eleventh blocked.
 */
export function clearRateLimits(compose: Compose) {
  compose(
    [
      "exec",
      "-T",
      "postgres",
      "psql",
      "-U",
      "rakazo",
      "-d",
      "rakazo",
      "--command",
      'DELETE FROM "rateLimit";',
    ],
    true,
    60_000,
  );
}
