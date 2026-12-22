# opra.tsv: headphone correction profiles

- **Source:** OPRA (https://github.com/opra-project/OPRA), file
  `https://opra.roonlabs.net/database_v1.jsonl`. The date and SHA-256 of the file it was built
  from are in the first line of `opra.tsv`.
- **Licence:** [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/legalcode), © the
  OPRA contributors. Profiles by AutoEq (Jaakko Pasanen) and oratory1990, some from Rtings data;
  each profile names its author. `opra.tsv` stays under CC BY-SA 4.0, unlike the code around it
  (GPL-3.0-or-later).
- **Changes from the source:** only the vendor, product name and form of each headphone and the
  author, details, link and filters of each profile are kept, in one line per model; profiles
  with a low-pass filter are left out, as are filters of 0 dB, profiles with the same filters as
  another of the same model, pictures and each profile's own preamp; control characters in texts
  are replaced by spaces; links other than `https://` are left out.

Rebuild with `scripts/update-opra.ps1`, by hand; never edit the file.
