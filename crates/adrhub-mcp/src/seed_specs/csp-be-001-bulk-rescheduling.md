# Spec: Bulk rescheduling

Status: in progress

## Problem Statement

When a unit's schedule slips, every appointment on it slips too: the flooring is late, so painting, cleaning and the final inspection all have to move. Today a property manager reschedules each appointment one by one, checking each technician's availability and fixing each Outlook event, and halfway through the moves begin to conflict with each other. If the manager gives up partway, the unit is left with some appointments moved and some not. There is no way to see the whole new plan, with its conflicts, before committing to it.

## Solution

A manager picks a unit, a start date and a target date, and the app builds a draft: every eligible appointment on the unit from the start date, shifted by the same number of days, with each proposed slot checked for conflicts. The draft lives in `unit_bulk_reschedule_draft` under one session id and expires after a fixed time. The manager fixes conflicting rows one at a time, either by asking the app to find the next free slot or by entering a slot by hand. Nothing changes until the manager confirms; then every chosen appointment is updated in one bulk update, which also moves its Outlook event and pushes the change to Salesforce, and the draft is deleted.

## User Stories

### Building the draft

1. As a property manager, I want to shift every appointment of a unit from one date to another in one action, so that a delay does not cost me an afternoon.
2. As a property manager, I want each proposed slot to keep its technician and original time of day, shifted by the day difference, so that the plan looks like the one I had.
3. As a property manager, I want appointments that are In Progress, Completed or Canceled left out of the draft, so that finished work is never moved.
4. As a property manager, I want each row to show whether it conflicts and why, so that I know which rows need attention.
5. As a developer, I want the draft to have a session id passed to every later call, so that two managers drafting the same unit don't overwrite each other.

### Fixing conflicts

6. As a property manager, I want to ask the app for the next free slot for a conflicting row, so that I don't search the technician's calendar myself.
7. As a property manager, I want to type a slot by hand when I know better, so that I can honour something only I know about.
8. As a property manager, I want each row to remember whether its slot was found automatically or set by hand, so that I can review my manual choices.
9. As a property manager, I want each change re-checked for conflicts against the technician's other appointments and Outlook events, so that a fix does not create a new clash.
10. As a scheduler, I want auto-find to respect property operating hours and holidays, so that the app never proposes Sunday night.

### Confirming or abandoning

11. As a property manager, I want to apply only the rows without conflicts, so that I can move what is ready and handle the rest later.
12. As a property manager, I want to apply every row, conflicts included, when I accept the clash, so that I am not blocked by a known overlap.
13. As a property manager, I want to exclude specific appointments when I confirm, so that one odd job can stay where it is.
14. As a technician, I want my Outlook events moved when the reschedule is confirmed, so that my calendar matches the new plan.
15. As a property manager, I want to cancel a draft and have nothing change, so that exploring a plan is safe.
16. As a developer, I want an expired draft refused on confirm, so that stale plans built on old availability are never applied.

## Implementation Decisions

- **Draft table.** `UnitBulkRescheduleDraft` (`models/unit_bulk_reschedule_draft.py`), created by migration `f3a1b2c4d5e6`, has a composite key (`session_id`, `service_appointment_id`), `resource_id`, `proposed_start`, `proposed_end`, `slot_source`, `has_conflict`, `conflict_reasons` and `expires_at`, indexed on session, session plus resource, and expiry.
- **Repository only.** `unit_bulk_reschedule_draft_repository.py` (`create_unit_bulk_reschedule_draft_rows`, `get_unit_bulk_reschedule_draft_rows`, `update_unit_bulk_reschedule_draft_row`, `delete_unit_bulk_reschedule_draft_rows`) is the only code that touches the table.
- **Eligibility.** `EXCLUDED_FROM_UNIT_BULK_RESCHEDULE` in `enums/service_appointment_status.py` (In Progress, Canceled, Completed) decides which appointments enter the draft.
- **Slot source.** `DraftSlotSourceEnum`: `auto_find` (backend calls `find_next_available_slot_service`) or `manual` (caller supplies `proposed_start` and `proposed_end`, validated in `UpdateUnitBulkRescheduleDraftItemRequest`). Null means system-seeded.
- **Apply mode.** `UnitBulkRescheduleRequest.mode` is `UnitBulkRescheduleModeEnum`: `resolved_only` applies rows with `has_conflict` false, `all` applies every row; `exclude_service_appointment_ids` removes rows. `UnitBulkRescheduleResponse` returns `rescheduled_count` and `skipped_count`.
- **Confirm reuses bulk update.** `reschedule_unit_bulk_draft_service` in `com_schedule_service.py` builds `BulkUpdateItemRequest` rows and calls `bulk_update_service_appointments_service`, so Outlook and MuleSoft updates follow the same path as a single reschedule, then deletes the session.
- **Routes.** `UNIT_BULK_SHIFT` (create), `UNIT_BULK_SHIFT_DRAFT_ITEM_UPDATE` (patch a row), `UNIT_BULK_SHIFT_APPOINTMENTS` (confirm) and `UNIT_BULK_SHIFT_DRAFT_DELETE` (cancel) in `api/v1/service_appointments.py`.

## Testing Decisions

- Test through the four routes against real Postgres, with Microsoft Graph and MuleSoft mocked at their clients.
- Cases that must exist: In Progress appointments are left out; `resolved_only` skips conflicting rows and reports them; an expired session is refused with 400; cancel leaves every appointment unchanged; confirm moves each Outlook event once.
- Assert conflict reasons after a manual edit that collides with an Outlook busy event.

## Out of Scope

- Rescheduling across several units or a whole property at once.
- Notifying residents of the new dates.
- Background cleanup of expired drafts; for now rows are deleted on confirm or cancel and ignored once expired.

## Further Notes

- Open question: should confirm be one transaction across all appointments, or keep applying row by row so one Graph failure does not block the rest?
- Expired draft cleanup is the next piece of work; the `expires_at` index is already in place for it.
