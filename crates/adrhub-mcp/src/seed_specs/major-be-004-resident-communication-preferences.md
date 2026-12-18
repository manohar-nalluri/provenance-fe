# Spec: Resident communication preferences

Status: in progress

## Problem Statement

Today notification_service only notifies staff: technicians and property managers hear about work orders through push and SMS, but the resident who reported the problem hears nothing unless they open the app or call the office. Residents want updates when a technician is assigned, on the way, or finished, but they do not all want them the same way: some want push, some only SMS, some email, and some none at all. Sending every update on every channel would annoy residents, cost SMS fees, and in some jurisdictions breach consent rules. Messages sent late at night for routine work, such as a dishwasher repair being scheduled, wake residents up and generate complaints to the property office.

## Solution

Each resident chooses one or more channels for work order updates: push, SMS, email, or none. The preference is stored per resident and read by notification_service before it fans out any resident-facing message, so a message is only sent on channels the resident has chosen. Quiet hours from 21:00 to 08:00 in the property's local time hold back every resident message except emergencies; held messages are sent when quiet hours end. Property local time is derived from the property's neighborhood timezone, which the SQS listener already looks up.

## User Stories

### Choosing channels

1. As a resident, I want to choose push, SMS, email or none for work order updates, so that I hear about my request the way I prefer.
2. As a resident, I want to choose more than one channel, so that I can get both push and email if I want a record.
3. As a resident, I want "none" to stop all routine updates, so that I am not contacted when I do not want to be.
4. As a resident, I want my choice to apply to all my work orders, so that I do not set it for each request.
5. As a property manager, I want new residents to default to push only, so that nobody is texted without opting in.
6. As a property manager, I want to see a resident's current preference on the work order, so that I know how they will hear about updates.

### Quiet hours

7. As a resident, I want no routine messages between 21:00 and 08:00 in my property's local time, so that I am not woken up.
8. As a resident, I want messages held during quiet hours delivered at 08:00, so that I still get the update.
9. As a resident, I want emergency updates delivered immediately even during quiet hours, so that I know help is on the way.
10. As a resident, I want only the latest held update for a work order sent at 08:00, so that I do not get a burst of stale messages.

### Delivery

11. As a service (notification_service), I want to read the resident's preference before fanning out, so that I only call the delivery services for chosen channels.
12. As a service, I want quiet hours computed from the property's neighborhood timezone, so that residents in different time zones are treated correctly.
13. As an on-call engineer, I want each skipped or held message logged with the reason (preference or quiet hours), so that "I never got a message" tickets can be answered.
14. As a developer, I want resident SMS built from templates in `sms_payload_constants.py`, so that wording and PII rules from the SMS spec still apply.

## Implementation Decisions

- **Preference storage.** A new `resident_communication_preferences` table owned by database_service, keyed by tenant code, with a set of channels; added by an Alembic revision.
- **Read before fan-out.** notification_service reads the preference through `make_api_call(DATABASE_SERVICE, ...)` in the work order processing path before calling `PushNotificationUtil` or `SMSNotificationUtil`.
- **Timezone from neighborhood.** Quiet hours reuse `SQSListenerService._get_timezone_for_neighborhood`; times are compared with helpers in `shared/utils/datetime_utils.py`.
- **Emergency bypass.** Messages from `EmergencyService` ignore quiet hours but still respect channel choice; "none" does not suppress emergency push.
- **Holding messages.** Held messages are re-queued on SQS with a delay until 08:00 local time instead of being stored in process memory.
- **Email channel.** Email delivery is a new sender in notification_service; until it ships, an email-only preference falls back to push and is logged.

## Testing Decisions

- Assert a resident with SMS only receives no push, and a resident with none receives no routine message.
- Freeze time at 22:30 property local time and assert a routine update is held and an emergency is sent.
- Assert only the latest held update per work order is delivered at 08:00.

## Out of Scope

- Per-work-order or per-event-type preferences.
- Resident-configurable quiet hours.
- Marketing or community messages; this covers work order updates only.

## Further Notes

- Default-to-push and the emergency bypass of "none" need sign-off from legal before release.
- Resident identifiers come from lease-holder data; PII must stay out of message bodies as required by the SMS spec.
