# Letting the app share to Google Drive and Dropbox

Better Record has no server: a video goes from the user's computer to the
user's own account. Google and Dropbox still want to know which app is
asking, so whoever builds the app registers it once with each. It is free.
Without its identifier, Dropbox is not offered, and Google Drive opens in the
browser beside the video, to be dropped in by hand. The published app has
both.

## Dropbox

1. On <https://www.dropbox.com/developers/apps>, *Create app*: *Scoped access*,
   *App folder*, and a name (users see it).
2. *Permissions* tab: tick `files.content.write` and `sharing.write`, submit.
3. *Settings* tab, *Redirect URIs*: add these three, exactly:
   - `http://127.0.0.1:47813/`
   - `http://127.0.0.1:47814/`
   - `http://127.0.0.1:47815/`
4. Copy the *App key*. The app secret is not used.
5. New apps are limited to a few users: *Apply for production* before
   publishing.

## Google Drive

1. On <https://console.cloud.google.com>, create a project and enable the
   *Google Drive API*.
2. *Google Auth Platform*: fill in the app's name and contact, audience
   *External*, and under *Data access* add only the scope
   `https://www.googleapis.com/auth/drive.file` (the files the app itself
   makes; it is not a sensitive scope).
3. *Clients*, *Create client*, type *Desktop app*. Copy the client ID and the
   client secret. For this type, Google does not treat it as a secret: it is
   in every copy of the app.
4. *Audience*, *Publish app*. While it is in testing, only the listed test
   users can sign in, and only for a week.

## Building with them

In `apps/desktop/src-tauri/sharing.env` (ignored by git), or as environment
variables of the same names:

```
BR_DROPBOX_APP_KEY=...
BR_GOOGLE_CLIENT_ID=...
BR_GOOGLE_CLIENT_SECRET=...
```
