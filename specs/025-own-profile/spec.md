# Feature: own nickname and picture

**Status**: in work, 2027-01-01, same branch and release as 024. PC and phone.

Owner: «What is the point of typing the nickname every time a room is made? Let it take the name of the account, with a button to set
your own. Add changing the picture and the nickname in the profile, on the PC and on the phone. Keep it locally.»

- **FR-001**: A room is opened and entered under the person's own nickname, else the account's name. Nothing is typed when either is known.
- **FR-002**: The room's first page shows that name with a button to change it. Without an account and a nickname the field is shown as before.
- **FR-003**: The profile (PC: Settings, phone: Profile) changes the nickname and the picture and gives back the account's ones.
- **FR-004**: Both are kept on the device only: nothing goes to YouTube, to the other device or to a room's members except the name.
- **FR-005**: Signing out leaves them in place.
- **FR-006**: The picture is cut to a square of 256 px before it is kept; what is not a picture is refused in words.

Out of scope: carrying them between the PC and the phone (owner: «not sure it is needed»), pictures in a room.
