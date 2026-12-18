// Package pricingconfig exposes the pricing contract's frozen legacy manifest.
package pricingconfig

import _ "embed"

//go:embed dex-v1.json
var legacyDEX string

func LegacyDEX() string { return legacyDEX }
