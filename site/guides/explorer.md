---
title: Explorer
description: Find an entity, trace its dependencies and compare catalog snapshots in the read-only explorer.
---

# Explorer

Use the read-only explorer to find the source of an unexpected value,
trace dependencies between entities and check when the value changed.

## Connect with a reader token

Open the root URL of your Cadastrum server. For the local Compose stack,
use `http://127.0.0.1:18080`. To start your own server, follow the
[Quickstart](/quickstart). The [CLI reference](/reference/cli) covers startup
options and the [configuration reference](/reference/configuration#auth)
lists access settings.

1. On **Overview**, select **Auth token** (the key icon).
2. In the field marked **Paste reader token or leave blank**, enter the token alone.
   The explorer adds the `Bearer` prefix.
3. Select **Apply**. The page reloads and the button reads **Token set**.
   To remove the token from this tab's session storage, select
   **Token set** › **Clear**.

Check the active snapshot number and activation time on **Overview**.
Under **Recent Source Imports**, check **State** and **Finished** for the
source you expect to see. A failed import can leave an older value in place.

## Find the source of an attribute

1. Go to **Overview** › **Entities**. Search by name, alias, IP or ID.
   Narrow the results by class or **Owner group**, then select **Filter**.
   Use **Reset** to clear the filters.
2. Select a name in the **Entity** column to open its detail page. Check
   **Identity Aliases** to confirm you have the right entity.
3. In **Attribute Provenance**, find the attribute and compare **Resolved Value**
   with **Winning Source**. If the value is unexpected, check the
   [precedence rules](/reference/configuration#model).

## Trace dependencies and assess impact

On the entity detail page, go to **Topology Neighborhood** › **Flow**.
The graph appears when the entity has directed edges. Start at
**Selected Entity**. **Dependents (-1)** shows direct dependents and
**Dependencies (+1)** shows direct dependencies.

- Set **Topology hop depth** to **1 hop** for direct neighbors, **2 hops**
  (the default) to include their neighbors, or **3 hops** to follow longer
  paths. If you see **Capped at 120 nodes**, select a neighboring node and
  choose **Open entity** to continue from there.
- Select an edge to inspect its **Source** and any **Attributes**. Choose
  **Select source** or **Select target** to inspect either endpoint. Switch
  to **Table** to follow the **From** and **To** links by ID.
- Select **Compute Blast Radius** to see counts of impacted entities and
  services. Follow an affected entity ID under **Blast Radius** to inspect it.

For the same neighborhood in an API client, see
[Query a topology neighborhood](/integrations#query-a-topology-neighborhood).

## Check ownership, drift and data quality

- **Overview** › **Services** lets you filter by service name, owner group,
  ITSM reference or organization. Check **Criticality** and **Hours** before
  planning a change.
- **Drift** lists desired and actual values that differ. Filter by entity,
  source or field. Compare **Desired Spec** with **Actual Result**, then
  follow the entity ID to check provenance.
- **Quality** lists data issues and ambiguities. Filter by kind, source or
  detail. Read **Issue Kind** and **Detail** together, especially when
  there is no linked entity.

## Compare snapshots and follow a change

Open **Snapshots** to see up to 50 snapshots. With at least two, the
explorer compares the latest pair automatically and displays the trend chart.

1. In **Snapshots** › **Snapshot Trends**, look for a jump in **Entities**,
   **Config Drifts** or **Quality Issues**. The horizontal axis shows snapshot
   numbers. Use **Snapshot History** to check activation times and states.
2. Choose a baseline in **From** and a later snapshot in **To**, then select
   **Compare**. Choose snapshots that have not expired.
3. Check **Added**, **Updated** and **Removed** for entity counts.
   **Drift Delta** and **Quality Delta** show the change in finding counts.
   Under **Updated Entities**, use **Changed Fields** to identify what changed.
4. Open **Changes** and filter the latest 200 entries by entity ID or change
   kind. Compare **Timestamp**, **State Transition** and **Attribute Diff**
   to trace individual changes. Select an entity ID to open its detail page.
