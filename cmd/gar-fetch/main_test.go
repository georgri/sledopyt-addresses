package main

import "testing"

func TestHouseParts(t *testing.T) {
	for _, tc := range []struct {
		h    houseObject
		want string
	}{
		{houseObject{HouseNum: "21", AddType1: "1", AddNum1: "14"}, "21к14"},
		{houseObject{HouseNum: "12/3", AddType1: "1", AddNum1: "2", AddType2: "2", AddNum2: "1"}, "12/3к2стр1"},
		{houseObject{HouseNum: "21А", AddType2: "4", AddNum2: "Б"}, "21алитб"},
		{houseObject{HouseNum: "7", AddType1: "3", AddNum1: "2"}, "7соор2"},
		{houseObject{HouseNum: "11", AddType1: "99", AddNum1: "3"}, ""},
	} {
		got, ok := tc.h.label()
		if got != tc.want || ok != (tc.want != "") {
			t.Errorf("%+v => %q, %t", tc.h, got, ok)
		}
	}
}
