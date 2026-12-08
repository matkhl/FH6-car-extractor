"""Import stock induction and gearing from an existing FH6 SQLite dump."""

import argparse
import json
import math
from pathlib import Path
import sqlite3
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path)
    parser.add_argument("workspace", type=Path)
    args = parser.parse_args()
    ratios = ", ".join(f"t.GearRatio{i}" for i in range(1, 11))
    query = f"""
        SELECT c.MediaName, a.Aspiration, c.SimRedlineAngVel, t.FinalDriveRatio,
               t.GearRatio0, t.NumGears, t.GearShiftTime, {ratios}
        FROM Data_Car c
        LEFT JOIN List_Aspiration a ON a.AspirationID = c.AspirationTypeId
        LEFT JOIN List_UpgradeDrivetrain d ON d.Ordinal = c.Id AND d.IsStock = 1
        LEFT JOIN List_UpgradeDrivetrainTransmission t ON t.DrivetrainID = d.DrivetrainID AND t.IsStock = 1
        WHERE c.MediaName IS NOT NULL AND c.MediaName != ''
        ORDER BY c.Id
    """
    cars = {}
    with sqlite3.connect(args.database.resolve().as_uri() + "?mode=ro", uri=True) as db:
        for car, aspiration, redline, final, reverse, count, shift, *gears in db.execute(query):
            entry = {}
            if aspiration:
                entry["aspiration"] = aspiration
            if redline and redline > 0:
                entry["redline_rpm"] = round(redline * 60 / math.tau, 2)
            # The stock transmission's NumGears includes its reverse gear.
            if count and 2 <= count <= 11 and final and final > 0 and reverse and reverse < 0:
                forward = gears[:count - 1]
                if all(g and g > 0 for g in forward) and shift is not None and shift >= 0:
                    entry["gearing"] = dict(final_drive=final, reverse=reverse, forward=forward,
                                            shift_seconds=shift)
            key = car.lower()
            if key in cars and cars[key] != entry:
                raise ValueError(f"Conflicting stock equipment records for {car}")
            cars[key] = entry
    if not cars:
        parser.error("No stock car records found")
    args.workspace.mkdir(parents=True, exist_ok=True)
    dst = args.workspace / "stock-audio-equipment.json"
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=args.workspace, delete=False) as out:
        json.dump(cars, out, sort_keys=True, allow_nan=False)
    Path(out.name).replace(dst)
    print(f"Imported stock audio equipment for {len(cars)} cars into {dst}")


if __name__ == "__main__":
    main()
