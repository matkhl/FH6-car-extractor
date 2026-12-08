"""Import stock tire sizes and tire model names from an existing FH6 SQLite dump."""

import argparse
import json
from pathlib import Path
import sqlite3
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path)
    parser.add_argument("workspace", type=Path, help="extractor workspace containing cars/")
    args = parser.parse_args()
    query = """
        SELECT c.MediaName, c.FrontTireWidthMM, c.FrontTireAspect, c.FrontWheelDiameterIN,
               c.RearTireWidthMM, c.RearTireAspect, c.RearWheelDiameterIN,
               b.ModelFrontTrackOuter, b.ModelRearTrackOuter, u.TireModelName
        FROM Data_Car c
        LEFT JOIN Data_CarBody b ON b.Id = c.Id * 1000
        LEFT JOIN List_UpgradeTireCompound u ON u.Ordinal = c.Id AND u.IsStock = 1
        ORDER BY c.Id, u.Id
    """
    cars = {}
    with sqlite3.connect(args.database.resolve().as_uri() + "?mode=ro", uri=True) as db:
        for car, fw, fa, fr, rw, ra, rr, ft, rt, compound in db.execute(query):
            if not car or not all(v and v > 0 for v in (fw, fa, fr, rw, ra, rr)):
                continue
            cars.setdefault(car.lower(), dict(front=[fw, fa, fr], rear=[rw, ra, rr],
                                              track_outer=[ft, rt], compound=compound))
    if not cars:
        parser.error("no stock tire dimensions found")
    args.workspace.mkdir(parents=True, exist_ok=True)
    destination = args.workspace / "wheel-fitments.json"
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=args.workspace,
                                     delete=False) as out:
        json.dump(cars, out, sort_keys=True, allow_nan=False)
    Path(out.name).replace(destination)
    print(f"Imported {len(cars)} cars into {destination}")


if __name__ == "__main__":
    main()
