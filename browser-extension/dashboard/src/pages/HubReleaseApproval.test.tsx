import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { expect, it, vi } from "vitest";
import { HubReleaseApproval } from "./HubReleaseApproval";
import { approveHubRelease, previewHubRelease } from "../server-api/market";

vi.mock("../server-api/market", () => ({ approveHubRelease: vi.fn(), previewHubRelease: vi.fn() }));
vi.mock("react-i18next", () => ({ useTranslation: () => ({ t: (key: string) => key }) }));

it("requires a fresh review when the server refuses the previously displayed digest", async () => {
  const pending = {
    listingId: "9448dac2-55c9-4157-a111-0903fcd95862", version: "1.0.0", state: "pending" as const,
    chainId: 91342, registry: "0x" + "12".repeat(20), env: "staging", profile: "hub-test",
    contentDigest: "0x" + "ab".repeat(32),
    contentJson: JSON.stringify([{ id: "test-rule", policy: "cedar A", manifest: { id: "test-rule" } }]),
  };
  const updated = { ...pending, version: "1.0.1", contentDigest: "0x" + "cd".repeat(32),
    contentJson: pending.contentJson.replace("cedar A", "cedar B") };
  vi.mocked(previewHubRelease).mockResolvedValueOnce(pending).mockResolvedValueOnce(updated);
  vi.mocked(approveHubRelease).mockRejectedValueOnce(new Error("reviewed content changed"))
    .mockResolvedValueOnce({ ...updated, state: "approved" });
  render(<QueryClientProvider client={new QueryClient()}><HubReleaseApproval userId="admin" /></QueryClientProvider>);
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "my-policy" } });
  fireEvent.click(screen.getByText("onchain.preview"));
  await screen.findByText("cedar A");
  fireEvent.click(screen.getByText("onchain.approve"));
  await screen.findByRole("alert");
  expect(vi.mocked(approveHubRelease).mock.calls[0][0].contentDigest).toBe(pending.contentDigest);
  expect((screen.getByText("onchain.approve") as HTMLButtonElement).disabled).toBe(true);
  fireEvent.click(screen.getByText("onchain.refresh"));
  await screen.findByText("cedar B");
  fireEvent.click(screen.getByText("onchain.approve"));
  await waitFor(() => expect(screen.queryByText("onchain.approve")).toBeNull());
  expect(vi.mocked(approveHubRelease).mock.calls[1][0]).toEqual(updated);
});
