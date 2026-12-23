# Curve tables with legacy property tags

Before UE 5.4, an array of structs saves one property tag for its elements between their count and
the first of them. These two tables were saved by Unreal 4.27.2 so that the curve `Keys` readers see
that tag as Unreal writes it. They hold the same rows, imported from one CSV:

```csv
---,0,1,2.5,10
Health,100,110.5,125,200
Speed,1,1.5,2,4
Empty_1,0,0,0,0
```

`CT_Simple` was imported with `RCIM_LINEAR` and has `FSimpleCurve` rows; `CT_Rich` was imported with
`RCIM_CUBIC` and has `FRichCurve` rows, whose tangents Unreal computed.

To make them again, write the CSV and run this with `UE4Editor-Cmd <project> -run=pythonscript` in an
empty project with the Python plugin enabled:

```python
import unreal

def import_table(name, interp_mode, csv):
    factory = unreal.CSVImportFactory()
    settings = factory.automated_import_settings
    settings.import_type = unreal.CSVImportType.ECSV_CURVE_TABLE
    settings.import_curve_interp_mode = interp_mode
    task = unreal.AssetImportTask()
    task.filename, task.factory = csv, factory
    task.destination_path, task.destination_name = "/Game", name
    task.automated = task.replace_existing = task.save = True
    unreal.AssetToolsHelpers.get_asset_tools().import_asset_tasks([task])
```

SHA-256 of the saved package bytes:

```text
CT_Rich.uasset c0ef30b82f44111faf9e2806f92d8d277c17f39417a28bf358b92cb9750fa079
CT_Simple.uasset 6a8845cae92355b4373eb9da3da4b9b727189fc990478466ed9ae524559c9ba0
```
