# Native library bridge

Keep one shared `Library` per native pick.
`open` binds the directory, canonical path, library ID and declared text root.
`check_selection` refuses a replaced directory or a changed library, even if discovery finds a valid ancestor.

For a delayed browse or read, pass the selection and request to `prepare` on the worker.
The opaque `Delivery` retains the native checks for the working and accepted parts of the result.
On the native thread, discard an obsolete selection or access number before calling `deliver`.
Add the request ID and checked access number and post synchronously inside its callback.
Only the editor can advertise editability.
On refusal send a fixed failure without response data.

Retain the returned `Access` for as long as its contribution is visible.
Poll `check_access` within seconds, including when the user is idle.
A changed source, withdrawn endpoint, changed accepted head or expired eligibility requires fresh admission.
Invalidate dependent entries and reject late replies under the previous access number.
When no entries remain, check the selection itself.
The bridge accepts only browse and read through this delayed interface.
It grants no approval to a page message.
