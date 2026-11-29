import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";

import { approveHubRelease, previewHubRelease } from "../server-api/market";

function PolicyContents({ content }: { content: string }) {
  const entries: Array<{ id: string; policy: string; manifest: unknown }> = JSON.parse(content);
  return entries.map(entry => (
    <div key={entry.id}>
      <strong>{entry.id}</strong>
      <pre>{entry.policy}</pre>
      <details><summary>Manifest</summary><pre>{JSON.stringify(entry.manifest, null, 2)}</pre></details>
    </div>
  ));
}

export function HubReleaseApproval({ userId }: { userId: string }) {
  const { t } = useTranslation("market");
  const [input, setInput] = useState("");
  const [slug, setSlug] = useState("");
  return (
    <section className="pp-card">
      <div className="pp-sec-head"><h2>{t("onchain.title")}</h2></div>
      <form onSubmit={(event) => { event.preventDefault(); setSlug(input.trim()); }}>
        <label>{t("onchain.slug")} <input className="pp-input" required value={input}
          onChange={(event) => { setInput(event.target.value); setSlug(""); }} /></label>{" "}
        <button type="submit" className="pp-btn" disabled={!input.trim()}>{t("onchain.preview")}</button>
      </form>
      {slug && <VersionReview key={slug} slug={slug} userId={userId} />}
    </section>
  );
}

/** Membership order is part of the signed set. A changed position is reviewable too. */
function changedPolicies(previous: string, current: string): string[] {
  function indexed(content: string) {
    const entries: Array<{ id: string }> = JSON.parse(content);
    return new Map(entries.map((entry, index) => [entry.id, JSON.stringify([index, entry])]));
  }
  const before = indexed(previous);
  const after = indexed(current);
  return [...new Set([...before.keys(), ...after.keys()])].filter(id => before.get(id) !== after.get(id));
}

function VersionReview({ slug, userId }: { slug: string; userId: string }) {
  const { t } = useTranslation("market");
  const client = useQueryClient();
  const key = ["market-onchain-review", userId, slug];
  const preview = useQuery({
    queryKey: key, queryFn: () => previewHubRelease(slug), retry: false,
    refetchOnWindowFocus: false, refetchOnReconnect: false,
  });
  const approval = useMutation({
    mutationFn: approveHubRelease,
    onSuccess: updated => { client.setQueryData(key, updated); },
  });
  const review = preview.data;
  const error = approval.error ?? preview.error;
  return (
    <div className="pp-release">
      {preview.isLoading && <p role="status">{t("onchain.loading")}</p>}
      {error && <p role="alert">{error.message}</p>}
      {review && <>
        <p><strong>{slug} · v{review.version}</strong> — {t(`onchain.status.${review.state}`)}</p>
        <p>GIWA {review.chainId} · <code>{review.env}/{review.profile}</code><br/>
          <code>{review.registry}</code></p>
        <p>SHA-256 <code>{review.contentDigest}</code></p>
        {review.previousPublication && <p>{t("onchain.changed")}{" "}
          {changedPolicies(review.previousPublication.contentJson, review.contentJson).join(", ") || t("onchain.same")}
        </p>}
        {review.previousPublication && <details>
          <summary>{t("onchain.previous", { version: review.previousPublication.version })}</summary>
          <PolicyContents content={review.previousPublication.contentJson} />
        </details>}
        <details open>
          <summary>{t("onchain.current")}</summary>
          <PolicyContents content={review.contentJson} />
        </details>
        {review.transactionHash && <p>{t("onchain.transaction")} <code>{review.transactionHash}</code></p>}
        {review.state === "pending" && <button type="button" className="pp-btn"
          disabled={approval.isPending || preview.isFetching || Boolean(error)}
          onClick={() => approval.mutate(review)}>{t("onchain.approve")}</button>}
      </>}
      {!preview.isLoading && <button type="button" className="pp-btn ghost"
        disabled={approval.isPending || preview.isFetching}
        onClick={() => { approval.reset(); void preview.refetch(); }}>{t("onchain.refresh")}</button>}
    </div>
  );
}
