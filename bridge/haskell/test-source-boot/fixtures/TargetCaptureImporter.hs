module TargetCaptureImporter where

import qualified TargetCaptureDependency as B

__user :: Bool
__user = B.result == 42

__tidepool_cell_pin_0_value :: Bool
__tidepool_cell_pin_0_value = __user

result :: Bool
result = __tidepool_cell_pin_0_value

__result :: Bool
__result = result
